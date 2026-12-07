//! Finding a request's secrets in what is kept or shown of it and of its
//! response, which may repeat what was sent: the [history](crate::history)
//! and the results of [asserts](crate::asserts).

use crate::http::PreparedRequest;
use crate::prepare::{base64, encode_component};
use crate::vars::HIDDEN;

/// A `Cookie` header with each value as `***`: `sid=***; theme=***`.
pub(crate) fn hide_cookies(header: &str) -> String {
    let pairs: Vec<String> = header.split(';').map(hide_cookie).collect();
    pairs.join(";")
}

/// `name=value` as `name=***`, and a nameless `value` as `***`. An empty
/// value stays empty.
fn hide_cookie(pair: &str) -> String {
    let (name, value) = match pair.find('=') {
        Some(at) => pair.split_at(at + 1),
        None => ("", pair),
    };
    if value.trim().is_empty() {
        return pair.to_owned();
    }
    format!("{name}{HIDDEN}")
}

/// What the history and the results of asserts must not hold: the secrets of
/// a request.
pub(crate) struct Secrets {
    /// Each secret in each of its forms, the longest first, none empty: a
    /// secret that contains another is hidden whole.
    pub(crate) needles: Vec<Vec<u8>>,
    /// The first bytes of `needles`.
    starts: [bool; 256],
}

impl Secrets {
    pub(crate) fn of(request: &PreparedRequest) -> Self {
        let mut secrets: Vec<&str> = request
            .redaction
            .secrets
            .iter()
            .map(|secret| secret.expose())
            .collect();
        for (name, value) in &request.headers {
            if ["authorization", "proxy-authorization"]
                .iter()
                .any(|auth| name.eq_ignore_ascii_case(auth))
            {
                // Without its scheme, which is no secret: `Bearer`.
                let value = value.trim();
                let credentials = value.split_once(' ').map_or(value, |(_, rest)| rest);
                secrets.push(credentials.trim());
            } else if name.eq_ignore_ascii_case("cookie") {
                secrets.push(value.trim());
            }
        }
        let user_info = user_info(&request.url);
        let basic = user_info.map(|(all, _)| base64(all.as_bytes()));
        secrets.extend(user_info.map(|(_, password)| password));
        secrets.extend(basic.as_deref());

        let mut needles: Vec<Vec<u8>> = secrets
            .into_iter()
            .filter(|secret| !secret.is_empty())
            .flat_map(forms)
            .map(String::into_bytes)
            .collect();
        needles.sort_by(|a, b| b.len().cmp(&a.len()).then_with(|| a.cmp(b)));
        needles.dedup();
        let mut starts = [false; 256];
        for needle in &needles {
            starts[usize::from(needle[0])] = true;
        }
        Secrets { needles, starts }
    }

    /// The first `max` bytes of `bytes` with each secret as `***`. One that
    /// starts in them and ends after is hidden too.
    pub(crate) fn hide_bytes(&self, bytes: &[u8], max: usize) -> Vec<u8> {
        let end = bytes.len().min(max);
        if self.needles.is_empty() {
            return bytes[..end].to_vec();
        }
        let mut out = Vec::with_capacity(end);
        let mut at = 0;
        while at < end {
            let rest = &bytes[at..];
            let found = if self.starts[usize::from(rest[0])] {
                self.needles.iter().find(|n| rest.starts_with(n))
            } else {
                None
            };
            match found {
                Some(needle) => {
                    out.extend_from_slice(HIDDEN.as_bytes());
                    at += needle.len();
                }
                None => {
                    out.push(rest[0]);
                    at += 1;
                }
            }
        }
        // `***` can be longer than what it hides.
        out.truncate(max);
        out
    }

    pub(crate) fn hide(&self, text: &str) -> String {
        // Needles are whole UTF-8 strings, so what is left is UTF-8.
        String::from_utf8_lossy(&self.hide_bytes(text.as_bytes(), usize::MAX)).into_owned()
    }

    /// The value of the response header `name`: a `Set-Cookie`'s cookie is
    /// hidden too, as the server has just created it.
    pub(crate) fn hide_response_header(&self, name: &str, value: &str) -> String {
        if name.eq_ignore_ascii_case("set-cookie") {
            let (pair, attributes) = value.split_at(value.find(';').unwrap_or(value.len()));
            hide_cookie(pair) + &self.hide(attributes)
        } else {
            self.hide(value)
        }
    }
}

/// `secret` as a server may repeat it: as it is, percent-encoded, with
/// spaces as `+`, and in a JSON string (with `/` escaped or not).
fn forms(secret: &str) -> [String; 5] {
    let mut encoded = String::new();
    encode_component(secret, &mut encoded);
    let plus = encoded.replace("%20", "+");
    let json = secret
        .replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('\n', "\\n")
        .replace('\r', "\\r")
        .replace('\t', "\\t");
    let json_slash = json.replace('/', "\\/");
    [secret.to_owned(), encoded, plus, json, json_slash]
}

/// `user:password` of a URL that has them, and the password.
fn user_info(url: &str) -> Option<(&str, &str)> {
    let rest = url.split_once("://")?.1;
    let authority = &rest[..rest.find(['/', '?', '#']).unwrap_or(rest.len())];
    let (user_info, _) = authority.rsplit_once('@')?;
    let (_, password) = user_info.split_once(':')?;
    Some((user_info, password))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_password_in_the_authority_is_one() {
        assert_eq!(user_info("http://ada:pw@api.test/"), Some(("ada:pw", "pw")));
        assert_eq!(user_info("http://api.test/a:b@c"), None);
        assert_eq!(user_info("http://ada@api.test"), None);
    }
}
