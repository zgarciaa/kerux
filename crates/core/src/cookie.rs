//! Cookies: `Set-Cookie` parsed into a [`Cookie`] (RFC 6265 section 5.2,
//! with RFC 6265bis's nameless cookies and `SameSite`), and a [`CookieJar`]
//! that keeps them between the requests of a collection for the session
//! ([Q20](../../../docs/open-questions.md#q20)): in memory only, never in
//! the collection.
//!
//! The jar follows RFC 6265 section 5.3 and 5.4 (domain and path matching,
//! host-only cookies, `Secure`, expiry, the order of the `Cookie` header)
//! and RFC 6265bis's `__Secure-` and `__Host-` prefixes. It has no public
//! suffix list: it refuses a `Domain` with no dot that is not the host
//! itself (`Domain=com`), but not one like `co.uk`.

use std::fmt;
use std::net::IpAddr;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// One cookie as a `Set-Cookie` header sets it.
#[derive(Clone, PartialEq, Eq)]
pub struct Cookie {
    /// Empty for a nameless cookie (`Set-Cookie: token`).
    pub name: String,
    pub value: String,
    /// The `Domain` attribute, lowercased, without its leading dot. `None`:
    /// the cookie goes back only to the host that set it.
    pub domain: Option<String>,
    /// The `Path` attribute. `None` when absent or not starting with `/`:
    /// the path of the URL that set it, up to its last `/`, applies.
    pub path: Option<String>,
    /// When it expires: from `Max-Age` (counted from when the response was
    /// received) or else `Expires`. `None`: a session cookie. A `Max-Age`
    /// of zero or less, or a date before 1970, is [`UNIX_EPOCH`]: expired.
    pub expires: Option<SystemTime>,
    pub secure: bool,
    pub http_only: bool,
    pub same_site: Option<SameSite>,
}

/// The `SameSite` attribute.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SameSite {
    Strict,
    Lax,
    None,
}

/// Values are session tokens more often than not: `Debug` prints `***` for
/// them, like every secret.
impl fmt::Debug for Cookie {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Cookie")
            .field("name", &self.name)
            .field("value", &format_args!("{}", crate::vars::HIDDEN))
            .field("domain", &self.domain)
            .field("path", &self.path)
            .field("expires", &self.expires)
            .field("secure", &self.secure)
            .field("http_only", &self.http_only)
            .field("same_site", &self.same_site)
            .finish()
    }
}

impl Cookie {
    /// Parses a `Set-Cookie` header value received at `now`. `None` when
    /// the header sets no cookie (no name and no value, or a control
    /// character in them). Unknown attributes and attributes with a bad
    /// value are ignored; the last of a repeated attribute wins.
    pub fn parse(header: &str, now: SystemTime) -> Option<Cookie> {
        let (pair, attributes) = header.split_once(';').unwrap_or((header, ""));
        let (name, value) = match pair.split_once('=') {
            Some((name, value)) => (name.trim(), value.trim()),
            None => ("", pair.trim()),
        };
        if (name.is_empty() && value.is_empty())
            || name.chars().chain(value.chars()).any(char::is_control)
        {
            return None;
        }
        let mut cookie = Cookie {
            name: name.to_owned(),
            value: value.to_owned(),
            domain: None,
            path: None,
            expires: None,
            secure: false,
            http_only: false,
            same_site: None,
        };
        let mut max_age = None;
        let mut expires = None;
        for attribute in attributes.split(';') {
            let (key, value) = attribute.split_once('=').unwrap_or((attribute, ""));
            let (key, value) = (key.trim(), value.trim());
            if key.eq_ignore_ascii_case("expires") {
                if let Some(at) = parse_cookie_date(value) {
                    expires = Some(at);
                }
            } else if key.eq_ignore_ascii_case("max-age") {
                if let Some(seconds) = parse_max_age(value) {
                    max_age = Some(seconds);
                }
            } else if key.eq_ignore_ascii_case("domain") {
                let domain = value.strip_prefix('.').unwrap_or(value);
                if !domain.is_empty() {
                    cookie.domain = Some(domain.to_ascii_lowercase());
                }
            } else if key.eq_ignore_ascii_case("path") {
                cookie.path = value.starts_with('/').then(|| value.to_owned());
            } else if key.eq_ignore_ascii_case("secure") {
                cookie.secure = true;
            } else if key.eq_ignore_ascii_case("httponly") {
                cookie.http_only = true;
            } else if key.eq_ignore_ascii_case("samesite") {
                let same_site = [
                    ("strict", SameSite::Strict),
                    ("lax", SameSite::Lax),
                    ("none", SameSite::None),
                ]
                .into_iter()
                .find(|(name, _)| value.eq_ignore_ascii_case(name));
                if let Some((_, same_site)) = same_site {
                    cookie.same_site = Some(same_site);
                }
            }
        }
        cookie.expires = match max_age {
            Some(seconds) if seconds <= 0 => Some(UNIX_EPOCH),
            Some(seconds) => Some(
                now.checked_add(Duration::from_secs(seconds.unsigned_abs()))
                    .unwrap_or_else(far_future),
            ),
            None => expires,
        };
        Some(cookie)
    }

    /// Whether it has expired at `now`.
    pub fn is_expired(&self, now: SystemTime) -> bool {
        self.expires.is_some_and(|at| at <= now)
    }
}

/// The parts of a URL that cookies depend on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CookieUrl<'a> {
    /// `https`.
    pub secure: bool,
    /// Lowercase; an IPv6 address may keep its brackets.
    pub host: &'a str,
    /// The URL's path, `/` at least.
    pub path: &'a str,
}

/// A cookie kept by a [`CookieJar`], with the domain and path it applies
/// to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StoredCookie {
    pub cookie: Cookie,
    /// The `Domain` attribute, or the host that set it.
    pub domain: String,
    /// Sent to `domain` only, not to its subdomains: the cookie had no
    /// `Domain`.
    pub host_only: bool,
    /// The `Path` attribute, or the default path of the URL that set it.
    pub path: String,
}

/// The cookies of one collection for the session. Cloning gives another
/// handle to the same jar; two handles are equal when they share it.
/// The client stores the cookies of every response it reads (redirects
/// included) and sends them with the next requests, unless a request sets
/// a `Cookie` header itself.
#[derive(Clone, Default)]
pub struct CookieJar {
    inner: Arc<Mutex<Jar>>,
}

#[derive(Default)]
struct Jar {
    /// In creation order: the `Cookie` header's tie break.
    cookies: Vec<StoredCookie>,
}

impl CookieJar {
    pub fn new() -> Self {
        Self::default()
    }

    /// Stores the cookies `set_cookie` (a response's `Set-Cookie` values)
    /// set for `url`, received at `now`. A cookie the URL may not set is
    /// ignored; one with the name, domain and path of a kept cookie
    /// replaces it (an expired one deletes it).
    pub fn store<'h>(
        &self,
        url: CookieUrl<'_>,
        set_cookie: impl IntoIterator<Item = &'h str>,
        now: SystemTime,
    ) {
        let mut jar = self.inner.lock().unwrap();
        for header in set_cookie {
            if let Some(cookie) = Cookie::parse(header, now) {
                jar.store(url, cookie, now);
            }
        }
    }

    /// The `Cookie` header value for a request to `url` at `now`: the
    /// cookies that apply, longest path first, then oldest first. `None`
    /// when none does. Expired cookies are dropped.
    pub fn header(&self, url: CookieUrl<'_>, now: SystemTime) -> Option<String> {
        let mut jar = self.inner.lock().unwrap();
        jar.cookies.retain(|stored| !stored.cookie.is_expired(now));
        let mut matching: Vec<&StoredCookie> = jar
            .cookies
            .iter()
            .filter(|stored| stored.applies_to(url))
            .collect();
        if matching.is_empty() {
            return None;
        }
        // Stable: equal paths keep creation order.
        matching.sort_by_key(|stored| std::cmp::Reverse(stored.path.len()));
        let mut header = String::new();
        for stored in matching {
            if !header.is_empty() {
                header.push_str("; ");
            }
            if !stored.cookie.name.is_empty() {
                header.push_str(&stored.cookie.name);
                header.push('=');
            }
            header.push_str(&stored.cookie.value);
        }
        Some(header)
    }

    /// Every cookie kept and not expired at `now`, in creation order.
    pub fn cookies(&self, now: SystemTime) -> Vec<StoredCookie> {
        let jar = self.inner.lock().unwrap();
        jar.cookies
            .iter()
            .filter(|stored| !stored.cookie.is_expired(now))
            .cloned()
            .collect()
    }

    /// Forgets every cookie.
    pub fn clear(&self) {
        self.inner.lock().unwrap().cookies.clear();
    }
}

impl Jar {
    fn store(&mut self, url: CookieUrl<'_>, cookie: Cookie, now: SystemTime) {
        let host = url.host;
        let (domain, host_only) = match &cookie.domain {
            Some(domain) if domain == host => (domain.clone(), false),
            Some(domain) => {
                // Without a public suffix list: a dotless domain is a TLD.
                if !domain.contains('.') || !domain_matches(host, domain) {
                    return;
                }
                (domain.clone(), false)
            }
            None => (host.to_owned(), true),
        };
        let path = cookie
            .path
            .clone()
            .unwrap_or_else(|| default_path(url.path));
        // RFC 6265bis: only a secure origin sets a Secure cookie, and the
        // name prefixes promise how the cookie was set.
        if cookie.secure && !url.secure {
            return;
        }
        if cookie.name.starts_with("__Secure-") && !cookie.secure {
            return;
        }
        if cookie.name.starts_with("__Host-")
            && (!cookie.secure || cookie.domain.is_some() || path != "/")
        {
            return;
        }
        let at = self.cookies.iter().position(|kept| {
            kept.cookie.name == cookie.name && kept.domain == domain && kept.path == path
        });
        let stored = StoredCookie {
            cookie,
            domain,
            host_only,
            path,
        };
        match (at, stored.cookie.is_expired(now)) {
            (Some(at), true) => {
                self.cookies.remove(at);
            }
            (None, true) => {}
            // Replaced in place: it keeps its creation order.
            (Some(at), false) => self.cookies[at] = stored,
            (None, false) => self.cookies.push(stored),
        }
    }
}

impl StoredCookie {
    fn applies_to(&self, url: CookieUrl<'_>) -> bool {
        let domain = if self.host_only {
            url.host == self.domain
        } else {
            domain_matches(url.host, &self.domain)
        };
        domain && path_matches(url.path, &self.path) && (url.secure || !self.cookie.secure)
    }
}

impl fmt::Debug for CookieJar {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let count = self.inner.lock().map_or(0, |jar| jar.cookies.len());
        f.debug_struct("CookieJar")
            .field("cookies", &count)
            .finish()
    }
}

impl PartialEq for CookieJar {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.inner, &other.inner)
    }
}

impl Eq for CookieJar {}

/// RFC 6265 section 5.1.3: `host` is `domain`, or a name under it (never
/// for an IP address).
fn domain_matches(host: &str, domain: &str) -> bool {
    host == domain
        || (host.len() > domain.len()
            && host.ends_with(domain)
            && host.as_bytes()[host.len() - domain.len() - 1] == b'.'
            && !is_ip(host))
}

fn is_ip(host: &str) -> bool {
    host.starts_with('[') || host.parse::<IpAddr>().is_ok()
}

/// RFC 6265 section 5.1.4: the URL path up to, not including, its last
/// `/`; `/` when that leaves nothing.
fn default_path(path: &str) -> String {
    match path.rfind('/') {
        Some(0) | None => "/".to_owned(),
        Some(last) => path[..last].to_owned(),
    }
}

/// RFC 6265 section 5.1.4: `path` is `cookie_path`, or is under it.
fn path_matches(path: &str, cookie_path: &str) -> bool {
    path == cookie_path
        || (path.starts_with(cookie_path)
            && (cookie_path.ends_with('/') || path.as_bytes()[cookie_path.len()] == b'/'))
}

/// `Max-Age`: an optional `-` and digits; anything else is ignored. Too
/// large saturates.
fn parse_max_age(value: &str) -> Option<i64> {
    let digits = value.strip_prefix('-').unwrap_or(value);
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let magnitude = digits.parse::<i64>().unwrap_or(i64::MAX);
    Some(if value.starts_with('-') {
        -magnitude
    } else {
        magnitude
    })
}

/// The latest expiry kept: the end of year 9999.
fn far_future() -> SystemTime {
    UNIX_EPOCH + Duration::from_secs(253_402_300_799)
}

/// RFC 6265 section 5.1.1: the lenient cookie date (`Wed, 21 Oct 2015
/// 07:28:00 GMT`, `Wednesday, 21-Oct-15 07:28:00 GMT`, `Wed Oct 21 07:28:00
/// 2015`, ...), always UTC. A date before 1970 is [`UNIX_EPOCH`].
pub fn parse_cookie_date(text: &str) -> Option<SystemTime> {
    let is_delimiter = |c: char| matches!(c, '\t' | ' '..='/' | ';'..='@' | '['..='`' | '{'..='~');
    let mut time = None;
    let mut day = None;
    let mut month = None;
    let mut year = None;
    for token in text.split(is_delimiter).filter(|t| !t.is_empty()) {
        if time.is_none()
            && let Some(hms) = parse_time(token)
        {
            time = Some(hms);
        } else if day.is_none()
            && let Some(n) = leading_number(token, 1, 2)
        {
            day = Some(n);
        } else if month.is_none()
            && let Some(m) = parse_month(token)
        {
            month = Some(m);
        } else if year.is_none()
            && let Some(n) = leading_number(token, 2, 4)
        {
            year = Some(n);
        }
    }
    let (hour, minute, second) = time?;
    let (day, month, mut year) = (day?, month?, year?);
    year += match year {
        70..=99 => 1900,
        0..=69 => 2000,
        _ => 0,
    };
    if !(1..=31).contains(&day) || year < 1601 || hour > 23 || minute > 59 || second > 59 {
        return None;
    }
    if day > days_in_month(year, month) {
        return None;
    }
    let days = days_from_civil(year, month, day);
    let seconds = days * 86_400 + i64::from(hour * 3600 + minute * 60 + second);
    Some(match u64::try_from(seconds) {
        Ok(seconds) => UNIX_EPOCH + Duration::from_secs(seconds),
        Err(_) => UNIX_EPOCH,
    })
}

/// `min..=max` digits at the start of `token`, then nothing or a non-digit
/// and anything.
fn leading_number(token: &str, min: usize, max: usize) -> Option<u32> {
    let digits = token.bytes().take_while(u8::is_ascii_digit).count();
    if !(min..=max).contains(&digits) {
        return None;
    }
    token[..digits].parse().ok()
}

/// `h:m:s`, each one or two digits, then nothing or a non-digit and
/// anything.
fn parse_time(token: &str) -> Option<(u32, u32, u32)> {
    let mut parts = token.splitn(3, ':');
    let hour = parts.next()?;
    let minute = parts.next()?;
    let second = parts.next()?;
    let whole =
        |part: &str| (1..=2).contains(&part.len()) && part.bytes().all(|b| b.is_ascii_digit());
    if !whole(hour) || !whole(minute) {
        return None;
    }
    Some((
        hour.parse().ok()?,
        minute.parse().ok()?,
        leading_number(second, 1, 2)?,
    ))
}

fn parse_month(token: &str) -> Option<u32> {
    const MONTHS: [&str; 12] = [
        "jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec",
    ];
    let prefix = token.get(..3)?;
    MONTHS
        .iter()
        .position(|m| prefix.eq_ignore_ascii_case(m))
        .map(|i| i as u32 + 1)
}

fn days_in_month(year: u32, month: u32) -> u32 {
    match month {
        2 if year.is_multiple_of(4) && (!year.is_multiple_of(100) || year.is_multiple_of(400)) => {
            29
        }
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

/// Days from 1970-01-01 to a proleptic Gregorian date (Howard Hinnant's
/// `days_from_civil`).
fn days_from_civil(year: u32, month: u32, day: u32) -> i64 {
    let year = i64::from(year) - i64::from(month <= 2);
    let era = year.div_euclid(400);
    let year_of_era = year - era * 400;
    let month = i64::from(month);
    let day_of_year = (153 * (month + if month > 2 { -3 } else { 9 }) + 2) / 5 + i64::from(day) - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    era * 146_097 + day_of_era - 719_468
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(seconds: u64) -> SystemTime {
        UNIX_EPOCH + Duration::from_secs(seconds)
    }

    /// 2015-10-21 07:28:00 UTC.
    const OCT_21_2015: u64 = 1_445_412_480;

    const NOW: u64 = 1_800_000_000;

    fn parse(header: &str) -> Cookie {
        Cookie::parse(header, at(NOW)).unwrap()
    }

    fn url(host: &str, path: &str) -> CookieUrl<'static> {
        CookieUrl {
            secure: false,
            host: Box::leak(host.to_owned().into_boxed_str()),
            path: Box::leak(path.to_owned().into_boxed_str()),
        }
    }

    fn https(host: &str, path: &str) -> CookieUrl<'static> {
        CookieUrl {
            secure: true,
            ..url(host, path)
        }
    }

    #[test]
    fn parses_name_value_and_every_attribute() {
        let cookie = parse(
            "sid=a1 b2; Domain=.Example.COM; Path=/api; Expires=Wed, 21 Oct 2015 07:28:00 GMT; \
             Secure; HttpOnly; SameSite=lax; Unknown=1",
        );
        assert_eq!(cookie.name, "sid");
        assert_eq!(cookie.value, "a1 b2");
        assert_eq!(cookie.domain.as_deref(), Some("example.com"));
        assert_eq!(cookie.path.as_deref(), Some("/api"));
        assert_eq!(cookie.expires, Some(at(OCT_21_2015)));
        assert!(cookie.secure && cookie.http_only);
        assert_eq!(cookie.same_site, Some(SameSite::Lax));
    }

    #[test]
    fn a_bare_cookie_has_no_attributes() {
        let cookie = parse("theme=dark");
        assert_eq!(
            cookie,
            Cookie {
                name: "theme".into(),
                value: "dark".into(),
                domain: None,
                path: None,
                expires: None,
                secure: false,
                http_only: false,
                same_site: None,
            }
        );
        // `=` inside the value, and an empty value.
        assert_eq!(parse("q=a=b").value, "a=b");
        assert_eq!(parse("empty=").value, "");
    }

    #[test]
    fn nameless_and_empty_cookies() {
        let nameless = parse("token123; Path=/");
        assert_eq!(
            (nameless.name.as_str(), nameless.value.as_str()),
            ("", "token123")
        );
        assert_eq!(Cookie::parse("", at(NOW)), None);
        assert_eq!(Cookie::parse("=; Path=/", at(NOW)), None);
        assert_eq!(Cookie::parse("a=b\x07", at(NOW)), None);
    }

    #[test]
    fn max_age_wins_over_expires_and_counts_from_now() {
        let cookie = parse("a=1; Max-Age=60; Expires=Wed, 21 Oct 2015 07:28:00 GMT");
        assert_eq!(cookie.expires, Some(at(NOW + 60)));
        let cookie = parse("a=1; Expires=Wed, 21 Oct 2015 07:28:00 GMT; Max-Age=60");
        assert_eq!(cookie.expires, Some(at(NOW + 60)));
        assert_eq!(parse("a=1; Max-Age=0").expires, Some(UNIX_EPOCH));
        assert_eq!(parse("a=1; Max-Age=-5").expires, Some(UNIX_EPOCH));
        assert!(parse("a=1; Max-Age=0").is_expired(at(NOW)));
        // A bad Max-Age is ignored, and Expires applies.
        let cookie = parse("a=1; Max-Age=1e3; Expires=Wed, 21 Oct 2015 07:28:00 GMT");
        assert_eq!(cookie.expires, Some(at(OCT_21_2015)));
        // A huge one saturates at the end of year 9999.
        assert_eq!(
            parse("a=1; Max-Age=99999999999999999999999").expires,
            Some(far_future())
        );
    }

    #[test]
    fn bad_attribute_values_are_ignored() {
        let cookie = parse("a=1; Path=api; Domain=; SameSite=sometimes; Expires=soon");
        assert_eq!(cookie.path, None);
        assert_eq!(cookie.domain, None);
        assert_eq!(cookie.same_site, None);
        assert_eq!(cookie.expires, None);
        // The last one wins.
        assert_eq!(parse("a=1; Path=/x; path=/y").path.as_deref(), Some("/y"));
    }

    #[test]
    fn cookie_dates_in_their_many_forms() {
        for text in [
            "Wed, 21 Oct 2015 07:28:00 GMT",
            "Wednesday, 21-Oct-15 07:28:00 GMT",
            "Wed Oct 21 07:28:00 2015",
            "21 october 2015 7:28:0",
            "Wed, 21-Oct-2015 07:28:00 UTC",
        ] {
            assert_eq!(parse_cookie_date(text), Some(at(OCT_21_2015)), "{text}");
        }
        assert_eq!(
            parse_cookie_date("Thu, 01 Jan 1970 00:00:00 GMT"),
            Some(UNIX_EPOCH)
        );
        assert_eq!(
            parse_cookie_date("Sat, 01 Jan 1900 00:00:00 GMT"),
            Some(UNIX_EPOCH)
        );
        assert_eq!(
            parse_cookie_date("Tue, 29 Feb 2028 12:00:00 GMT"),
            Some(at(1_835_438_400))
        );
        for bad in [
            "",
            "Wed, 21 Oct 2015",
            "Wed, 32 Oct 2015 07:28:00 GMT",
            "Wed, 21 Foo 2015 07:28:00 GMT",
            "Wed, 21 Oct 2015 24:00:00 GMT",
            "Fri, 30 Feb 2015 07:28:00 GMT",
            "Mon, 01 Jan 1600 00:00:00 GMT",
            "Wed, 21 Oct 2015 07:28 GMT",
        ] {
            assert_eq!(parse_cookie_date(bad), None, "{bad}");
        }
    }

    #[test]
    fn debug_hides_the_value() {
        let shown = format!("{:?}", parse("sid=s3cr3t"));
        assert!(!shown.contains("s3cr3t"), "{shown}");
        assert!(shown.contains("***"), "{shown}");
    }

    #[test]
    fn a_cookie_goes_back_to_its_host_and_path() {
        let jar = CookieJar::new();
        let now = at(NOW);
        jar.store(url("api.test", "/v1/login"), ["sid=1"], now);
        // Default path: up to the last `/`.
        assert_eq!(
            jar.header(url("api.test", "/v1/users"), now).as_deref(),
            Some("sid=1")
        );
        assert_eq!(
            jar.header(url("api.test", "/v1"), now).as_deref(),
            Some("sid=1")
        );
        assert_eq!(jar.header(url("api.test", "/v10"), now), None);
        assert_eq!(jar.header(url("api.test", "/"), now), None);
        // Host-only: not a subdomain, not another host.
        assert_eq!(jar.header(url("eu.api.test", "/v1/x"), now), None);
        assert_eq!(jar.header(url("other.test", "/v1/x"), now), None);
    }

    #[test]
    fn a_domain_cookie_goes_to_subdomains() {
        let jar = CookieJar::new();
        let now = at(NOW);
        jar.store(
            url("eu.api.test", "/"),
            ["d=1; Domain=api.test; Path=/"],
            now,
        );
        assert_eq!(
            jar.header(url("api.test", "/"), now).as_deref(),
            Some("d=1")
        );
        assert_eq!(
            jar.header(url("x.eu.api.test", "/a"), now).as_deref(),
            Some("d=1")
        );
        assert_eq!(jar.header(url("badapi.test", "/"), now), None);
        // A domain the host is not under, or a dotless one, is refused.
        jar.store(url("eu.api.test", "/"), ["e=1; Domain=other.test"], now);
        jar.store(url("eu.api.test", "/"), ["f=1; Domain=test"], now);
        assert_eq!(jar.cookies(now).len(), 1);
        // A host may name itself, dotless or not.
        jar.store(url("localhost", "/"), ["g=1; Domain=localhost"], now);
        assert_eq!(
            jar.header(url("localhost", "/"), now).as_deref(),
            Some("g=1")
        );
        // IP addresses match exactly only.
        jar.store(url("127.0.0.1", "/"), ["h=1; Domain=0.0.1"], now);
        jar.store(url("127.0.0.1", "/"), ["i=1"], now);
        assert_eq!(
            jar.header(url("127.0.0.1", "/"), now).as_deref(),
            Some("i=1")
        );
    }

    #[test]
    fn secure_cookies_need_https_both_ways() {
        let jar = CookieJar::new();
        let now = at(NOW);
        jar.store(url("api.test", "/"), ["s=1; Secure"], now);
        assert!(jar.cookies(now).is_empty(), "set over http");
        jar.store(https("api.test", "/"), ["s=1; Secure; Path=/"], now);
        assert_eq!(jar.header(url("api.test", "/"), now), None);
        assert_eq!(
            jar.header(https("api.test", "/"), now).as_deref(),
            Some("s=1")
        );
    }

    #[test]
    fn name_prefixes_are_enforced() {
        let jar = CookieJar::new();
        let now = at(NOW);
        let site = https("api.test", "/a/b");
        jar.store(site, ["__Secure-a=1"], now);
        jar.store(site, ["__Host-b=1; Secure; Path=/; Domain=api.test"], now);
        jar.store(site, ["__Host-c=1; Secure"], now); // default path /a
        assert!(jar.cookies(now).is_empty());
        jar.store(
            site,
            ["__Secure-a=1; Secure", "__Host-b=1; Secure; Path=/"],
            now,
        );
        assert_eq!(jar.cookies(now).len(), 2);
    }

    #[test]
    fn the_header_lists_longer_paths_first_then_older() {
        let jar = CookieJar::new();
        let now = at(NOW);
        let site = url("api.test", "/");
        jar.store(
            site,
            ["a=1; Path=/", "b=2; Path=/v1/users", "c=3; Path=/v1"],
            now,
        );
        jar.store(site, ["d=4; Path=/"], now);
        assert_eq!(
            jar.header(url("api.test", "/v1/users/7"), now).as_deref(),
            Some("b=2; c=3; a=1; d=4")
        );
        jar.store(site, ["token; Path=/"], now);
        assert_eq!(
            jar.header(url("api.test", "/"), now).as_deref(),
            Some("a=1; d=4; token")
        );
    }

    #[test]
    fn a_cookie_is_replaced_in_place_and_deleted_by_expiring() {
        let jar = CookieJar::new();
        let now = at(NOW);
        let site = url("api.test", "/");
        jar.store(site, ["a=1; Path=/", "b=2; Path=/"], now);
        jar.store(site, ["a=9; Path=/"], now);
        assert_eq!(jar.header(site, now).as_deref(), Some("a=9; b=2"));
        // Same name, other path: another cookie.
        jar.store(url("api.test", "/x/y"), ["a=7"], now);
        assert_eq!(jar.cookies(now).len(), 3);
        jar.store(site, ["a=; Path=/; Max-Age=0"], now);
        assert_eq!(jar.header(site, now).as_deref(), Some("b=2"));
        // Deleting what is not there stores nothing.
        jar.store(site, ["z=1; Expires=Thu, 01 Jan 1970 00:00:00 GMT"], now);
        assert_eq!(jar.cookies(now).len(), 2);
    }

    #[test]
    fn expired_cookies_are_not_sent() {
        let jar = CookieJar::new();
        let site = url("api.test", "/");
        jar.store(
            site,
            ["short=1; Max-Age=10", "long=1; Max-Age=100"],
            at(NOW),
        );
        assert_eq!(
            jar.header(site, at(NOW + 9)).as_deref(),
            Some("short=1; long=1")
        );
        assert_eq!(jar.header(site, at(NOW + 10)).as_deref(), Some("long=1"));
        assert_eq!(jar.cookies(at(NOW + 10)).len(), 1);
        jar.clear();
        assert_eq!(jar.header(site, at(NOW)), None);
    }

    #[test]
    fn handles_share_one_jar() {
        let jar = CookieJar::new();
        let other = jar.clone();
        other.store(url("api.test", "/"), ["a=1"], at(NOW));
        assert_eq!(jar.cookies(at(NOW)).len(), 1);
        assert_eq!(jar, other);
        assert_ne!(jar, CookieJar::new());
        assert_eq!(format!("{jar:?}"), "CookieJar { cookies: 1 }");
    }
}
