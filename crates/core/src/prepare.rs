//! From a request file to the wire: [`prepare`] turns a
//! [`ResolvedRequest`] (every variable replaced) into the
//! [`PreparedRequest`] an [`HttpClient`](crate::HttpClient) sends. The CLI
//! and the GUI go through here; neither builds a request itself.
//!
//! The query params are percent-encoded here, once
//! ([spec](../../../docs/collection-format.md#request-file)): their values
//! are written as the user sees them, and a query string written by hand in
//! `url` is kept as written. Bodies are Phase 1 milestone 8 and auth is
//! milestone 9: until then a prepared request has neither.

use crate::http::{PreparedRequest, SendOptions};
use crate::model::Request;
use crate::vars::{
    OnUnresolved, ResolveError, ResolvedRequest, Scope, SecretStore, resolve_request,
};

/// The request to send: method, URL with the enabled query params appended
/// and encoded, and the enabled headers in file order. Disabled params and
/// headers are already left out of `resolved`.
pub fn prepare(resolved: ResolvedRequest, options: SendOptions) -> PreparedRequest {
    let url = url_with_query(
        resolved.url.as_str(),
        resolved
            .query
            .iter()
            .map(|(name, value)| (name.as_str(), value.as_str())),
    );
    PreparedRequest {
        method: resolved.method.as_str().to_owned(),
        url,
        headers: resolved
            .headers
            .into_iter()
            .map(|(name, value)| (name.into_string(), value.into_string()))
            .collect(),
        body: Vec::new(),
        options,
    }
}

/// Resolves `request` in `scope` and prepares it: what a run does for each
/// request.
pub fn prepare_request(
    scope: &Scope<'_>,
    request: &Request,
    secrets: &dyn SecretStore,
    on_unresolved: OnUnresolved,
    options: SendOptions,
) -> Result<PreparedRequest, ResolveError> {
    Ok(prepare(
        resolve_request(scope, request, secrets, on_unresolved)?,
        options,
    ))
}

/// `url` with `query` appended: after a query string already in `url`
/// (joined with `&`), before a `#fragment`. Names and values are
/// percent-encoded with [`encode_component`]; a param with an empty value is
/// sent as its name alone (`?flag`), as Postman does. `url` itself is not
/// touched: a query written by hand in it is sent as written.
pub fn url_with_query<'q>(
    url: &str,
    query: impl IntoIterator<Item = (&'q str, &'q str)>,
) -> String {
    let (base, fragment) = match url.find('#') {
        Some(at) => url.split_at(at),
        None => (url, ""),
    };
    let mut out = String::with_capacity(url.len() + 32);
    out.push_str(base);
    let mut separator = match base.find('?') {
        None => Some('?'),
        Some(_) if base.ends_with(['?', '&']) => None,
        Some(_) => Some('&'),
    };
    for (name, value) in query {
        if let Some(separator) = separator {
            out.push(separator);
        }
        separator = Some('&');
        encode_component(name, &mut out);
        if !value.is_empty() {
            out.push('=');
            encode_component(value, &mut out);
        }
    }
    out.push_str(fragment);
    out
}

/// Appends `text` percent-encoded: RFC 3986's unreserved characters
/// (`A-Z a-z 0-9 - . _ ~`) as they are, every other byte of its UTF-8 as
/// `%XX` (uppercase). A space is `%20`, never `+`; a `%` is `%25`, so text
/// that looks encoded is encoded again (values are literal).
pub fn encode_component(text: &str, out: &mut String) {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~') {
            out.push(char::from(byte));
        } else {
            out.push('%');
            out.push(char::from(HEX[usize::from(byte >> 4)]));
            out.push(char::from(HEX[usize::from(byte & 0xF)]));
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::path::PathBuf;
    use std::time::Duration;

    use super::*;
    use crate::http::Redirects;
    use crate::model::{
        Auth, Collection, CollectionFile, CollectionId, Item, Method, Param, RequestEntry,
        Revision, SPEC_VERSION, VariableDecls, Variables,
    };
    use crate::vars::NoSecrets;

    fn encoded(text: &str) -> String {
        let mut out = String::new();
        encode_component(text, &mut out);
        out
    }

    #[test]
    fn components_encode_everything_but_unreserved() {
        let cases = [
            ("abcXYZ019-._~", "abcXYZ019-._~"),
            ("a b", "a%20b"),
            ("José", "Jos%C3%A9"),
            ("日本", "%E6%97%A5%E6%9C%AC"),
            ("😀", "%F0%9F%98%80"),
            ("&=?#+/", "%26%3D%3F%23%2B%2F"),
            (":@!$'()*,;", "%3A%40%21%24%27%28%29%2A%2C%3B"),
            ("[]{}|\\^`\"<>", "%5B%5D%7B%7D%7C%5C%5E%60%22%3C%3E"),
            ("100%", "100%25"),
            ("a%20b", "a%2520b"),
            ("\n\t", "%0A%09"),
            ("", ""),
        ];
        for (text, want) in cases {
            assert_eq!(encoded(text), want, "{text:?}");
        }
    }

    #[test]
    fn query_params_are_appended_once() {
        let q = |url: &str, query: &[(&str, &str)]| url_with_query(url, query.iter().copied());
        let pairs = [("q", "a b"), ("tag", "x"), ("tag", "y")];
        assert_eq!(q("http://h/p", &pairs), "http://h/p?q=a%20b&tag=x&tag=y");
        // A query written by hand is kept as written, then `&`.
        assert_eq!(
            q("http://h/p?x=a%20b", &pairs),
            "http://h/p?x=a%20b&q=a%20b&tag=x&tag=y"
        );
        assert_eq!(q("http://h/p?", &[("a", "1")]), "http://h/p?a=1");
        assert_eq!(q("http://h/p?x=1&", &[("a", "1")]), "http://h/p?x=1&a=1");
        // The fragment stays last.
        assert_eq!(q("http://h/p#top", &[("a", "1")]), "http://h/p?a=1#top");
        assert_eq!(q("http://h/p?x#t?y", &[("a", "1")]), "http://h/p?x&a=1#t?y");
        // No params: the URL as is.
        assert_eq!(q("http://h/p?x=1#t", &[]), "http://h/p?x=1#t");
        // An empty value: the name alone.
        assert_eq!(
            q("http://h/", &[("flag", ""), ("a", "1")]),
            "http://h/?flag&a=1"
        );
        // Names are encoded too.
        assert_eq!(q("http://h/", &[("a b[]", "c")]), "http://h/?a%20b%5B%5D=c");
    }

    fn collection(request: Request, variables: VariableDecls) -> Collection {
        Collection {
            root: PathBuf::from("test"),
            file: CollectionFile {
                version: SPEC_VERSION,
                id: CollectionId::try_from("0b6f6a3e-5d2c-4f1e-9a7b-3c8d2e1f4a50".to_owned())
                    .unwrap(),
                name: "Test".into(),
                description: None,
                order: Vec::new(),
                variables,
                auth: Auth::None,
            },
            revision: Revision::of(b""),
            items: vec![Item::Request(RequestEntry {
                file_name: "r.toml".into(),
                request,
                revision: Revision::of(b""),
            })],
            environments: BTreeMap::new(),
            broken_environments: BTreeMap::new(),
            warnings: Vec::new(),
        }
    }

    fn disabled(name: &str, value: &str) -> Param {
        Param {
            enabled: false,
            ..Param::new(name, value)
        }
    }

    #[test]
    fn a_request_file_becomes_the_request_to_send() {
        let request = Request {
            name: "Search".into(),
            description: None,
            method: Method::try_from("PROPFIND".to_owned()).unwrap(),
            url: "{{base}}/search?raw=1".into(),
            query: vec![
                Param::new("q", "{{term}}"),
                disabled("debug", "{{undefined}}"),
                Param::new("lang", "es"),
            ],
            headers: vec![
                Param::new("Accept", "application/json"),
                disabled("X-Off", "{{undefined}}"),
                Param::new("X-Term", "{{term}}"),
                Param::new("Accept", "text/plain"),
            ],
            variables: Variables::default(),
            auth: Auth::None,
            body: None,
            asserts: Vec::new(),
        };
        let variables = [("base", "http://127.0.0.1:1"), ("term", "café & té")]
            .into_iter()
            .map(|(name, value)| (name, crate::model::Variable::Value(value.to_owned())))
            .collect();
        let collection = collection(request, variables);
        let cli = Variables::default();
        let run = Scope::new(&collection, None, &cli).unwrap();
        let (scope, request) = run.for_request("r.toml").unwrap();
        let options = SendOptions {
            timeout: Some(Duration::from_millis(200)),
            redirects: Redirects::Manual,
        };

        let prepared =
            prepare_request(&scope, request, &NoSecrets, OnUnresolved::Error, options).unwrap();
        assert_eq!(
            prepared,
            PreparedRequest {
                method: "PROPFIND".into(),
                url: "http://127.0.0.1:1/search?raw=1&q=caf%C3%A9%20%26%20t%C3%A9&lang=es".into(),
                headers: vec![
                    ("Accept".into(), "application/json".into()),
                    ("X-Term".into(), "café & té".into()),
                    ("Accept".into(), "text/plain".into()),
                ],
                body: Vec::new(),
                options,
            }
        );
    }

    #[test]
    fn default_options_follow_q28() {
        let options = SendOptions::default();
        assert_eq!(options.timeout, Some(Duration::from_secs(30)));
        assert_eq!(options.redirects, Redirects::Follow { max: 10 });
        assert_eq!(PreparedRequest::new("GET", "http://h/").options, options);
    }
}
