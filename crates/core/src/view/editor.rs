//! The request editor: the edits it makes to a request (method, URL, the
//! params and headers tables) and which of the `{{variables}}` it shows
//! resolve.
//!
//! The editor holds a whole [`Request`]; what it does not edit yet (body,
//! auth, asserts) comes from the file and goes back to it unchanged.

use std::collections::HashSet;
use std::ops::Range;

use crate::model::{Method, Param, Request, SecretRef, Sensitive};
use crate::vars::{
    OnUnresolved, Piece, Resolver, Scope, SecretError, SecretKey, SecretStore, parse,
};
use crate::view::query;

/// One of the editor's key / value tables.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Rows {
    /// The query params.
    Params,
    Headers,
}

impl Rows {
    /// The rows of `request`.
    pub fn of(self, request: &Request) -> &[Param] {
        match self {
            Rows::Params => &request.query,
            Rows::Headers => &request.headers,
        }
    }

    fn of_mut(self, request: &mut Request) -> &mut Vec<Param> {
        match self {
            Rows::Params => &mut request.query,
            Rows::Headers => &mut request.headers,
        }
    }
}

/// One change the editor makes to its request.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Edit {
    Method(Method),
    /// The URL as typed: its query becomes the params ([`query::split_url`]).
    Url(String),
    Name(Rows, usize, String),
    Value(Rows, usize, String),
    Enabled(Rows, usize, bool),
    /// An empty, enabled row at the end.
    Add(Rows),
    Remove(Rows, usize),
    /// The row at `from` goes to `to`, its index once moved.
    Move {
        rows: Rows,
        from: usize,
        to: usize,
    },
}

/// Applies `edit` to `request`. Returns whether the URL the editor shows
/// ([`editor_url`]) may have changed, so that it is shown again; never for
/// [`Edit::Url`], which the user is typing. An edit of a row that is not
/// there changes nothing.
pub fn apply(request: &mut Request, edit: Edit) -> bool {
    let params = |rows: Rows| rows == Rows::Params;
    match edit {
        Edit::Method(method) => {
            request.method = method;
            false
        }
        Edit::Url(text) => {
            let (url, query) = query::split_url(&text, &request.query);
            request.url = url;
            request.query = query;
            false
        }
        Edit::Name(rows, index, name) => match rows.of_mut(request).get_mut(index) {
            Some(row) if row.name != name => {
                row.name = name;
                params(rows) && row.enabled
            }
            _ => false,
        },
        Edit::Value(rows, index, value) => match rows.of_mut(request).get_mut(index) {
            Some(row) if row.value != value => {
                row.value = value;
                params(rows) && row.enabled
            }
            _ => false,
        },
        Edit::Enabled(rows, index, enabled) => match rows.of_mut(request).get_mut(index) {
            Some(row) if row.enabled != enabled => {
                row.enabled = enabled;
                params(rows) && !is_empty(row)
            }
            _ => false,
        },
        Edit::Add(rows) => {
            rows.of_mut(request).push(Param::new("", ""));
            false
        }
        Edit::Remove(rows, index) => {
            let list = rows.of_mut(request);
            if index >= list.len() {
                return false;
            }
            let row = list.remove(index);
            params(rows) && row.enabled && !is_empty(&row)
        }
        Edit::Move { rows, from, to } => {
            let list = rows.of_mut(request);
            if from >= list.len() || to >= list.len() || from == to {
                return false;
            }
            let row = list.remove(from);
            let shown = row.enabled && !is_empty(&row);
            list.insert(to, row);
            params(rows) && shown
        }
    }
}

/// The URL the editor shows for `request`: its `url` and its enabled params
/// ([`query::editor_url`]), without the rows that are still empty.
pub fn editor_url(request: &Request) -> String {
    let query: Vec<Param> = request
        .query
        .iter()
        .filter(|row| !is_empty(row))
        .cloned()
        .collect();
    query::editor_url(&request.url, &query)
}

/// `request` as it is saved: without the rows whose name and value are both
/// empty, added and never filled.
pub fn for_saving(mut request: Request) -> Request {
    request.query.retain(|row| !is_empty(row));
    request.headers.retain(|row| !is_empty(row));
    request
}

/// Whether the editor's `request` differs from the `saved` one, rows still
/// empty aside. The name does not count: the tree renames requests, not
/// the editor.
pub fn is_edited(request: &Request, saved: &Request) -> bool {
    let rows = |request: &Request, rows: Rows| {
        rows.of(request)
            .iter()
            .filter(|row| !is_empty(row))
            .cloned()
            .collect::<Vec<_>>()
    };
    let bare = |request: &Request| Request {
        name: String::new(),
        query: Vec::new(),
        headers: Vec::new(),
        ..request.clone()
    };
    bare(request) != bare(saved)
        || rows(request, Rows::Params) != rows(saved, Rows::Params)
        || rows(request, Rows::Headers) != rows(saved, Rows::Headers)
}

fn is_empty(row: &Param) -> bool {
    query::is_blank(row)
}

/// Where a variable is in a text the editor shows, and whether it resolves.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VariableSpan {
    /// Byte range of `{{name}}`, braces included.
    pub range: Range<usize>,
    pub resolved: bool,
}

/// The names that resolve where a request is, for highlighting: worked out
/// once per load of the collection, without reading a secret. A secret
/// counts as resolved: whether the keychain has it is known only when the
/// request is sent.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Resolvable {
    names: HashSet<String>,
}

impl Resolvable {
    /// The names of `scope` whose values resolve: they use only names that
    /// resolve too, with no cycle and no more than
    /// [`MAX_DEPTH`](crate::vars::MAX_DEPTH) levels.
    pub fn new(scope: &Scope<'_>) -> Self {
        let names = scope
            .names()
            .into_iter()
            .filter(|name| {
                let mut resolver = Resolver::new(scope, &Unread, OnUnresolved::Error);
                let template = format!("{{{{{name}}}}}");
                resolver
                    .text(&template, crate::vars::Field::Url)
                    .and_then(|_| resolver.finish())
                    .is_ok()
            })
            .map(str::to_owned)
            .collect();
        Resolvable { names }
    }

    pub fn resolves(&self, name: &str) -> bool {
        self.names.contains(name)
    }

    /// The variables of `template`, in order.
    pub fn spans(&self, template: &str) -> Vec<VariableSpan> {
        parse(template)
            .into_iter()
            .filter_map(|(range, piece)| match piece {
                Piece::Variable(name) => Some(VariableSpan {
                    range,
                    resolved: self.resolves(name),
                }),
                Piece::Text(_) => None,
            })
            .collect()
    }
}

/// Gives every secret an empty value without reading it.
struct Unread;

impl SecretStore for Unread {
    fn get(&self, _: &SecretKey<'_>, _: &SecretRef) -> Result<Sensitive, SecretError> {
        Ok(Sensitive::new(""))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Variable, VariableDecls, Variables};
    use crate::view::tree::tests::{collection, entry, folder, request};

    fn with_query(url: &str, query: &[(&str, &str, bool)]) -> Request {
        let mut request = request("R", "GET", url);
        request.query = query
            .iter()
            .map(|(name, value, enabled)| Param {
                enabled: *enabled,
                ..Param::new(*name, *value)
            })
            .collect();
        request
    }

    #[test]
    fn table_edits_show_in_the_url() {
        let mut r = with_query("/a", &[("a", "1", true), ("x", "0", false)]);
        assert!(apply(&mut r, Edit::Value(Rows::Params, 0, "2".into())));
        assert_eq!(editor_url(&r), "/a?a=2");
        // A disabled row is not in the URL until it is enabled.
        assert!(!apply(&mut r, Edit::Name(Rows::Params, 1, "y".into())));
        assert!(apply(&mut r, Edit::Enabled(Rows::Params, 1, true)));
        assert_eq!(editor_url(&r), "/a?a=2&y=0");
        assert!(apply(
            &mut r,
            Edit::Move {
                rows: Rows::Params,
                from: 1,
                to: 0
            }
        ));
        assert_eq!(editor_url(&r), "/a?y=0&a=2");
        // A new row shows once it has a name or a value.
        assert!(!apply(&mut r, Edit::Add(Rows::Params)));
        assert_eq!(editor_url(&r), "/a?y=0&a=2");
        assert!(apply(&mut r, Edit::Name(Rows::Params, 2, "q".into())));
        assert_eq!(editor_url(&r), "/a?y=0&a=2&q");
        assert!(apply(&mut r, Edit::Remove(Rows::Params, 0)));
        assert_eq!(editor_url(&r), "/a?a=2&q");
        // Headers and rows that are not there do not touch the URL.
        assert!(!apply(&mut r, Edit::Add(Rows::Headers)));
        assert!(!apply(&mut r, Edit::Value(Rows::Headers, 0, "x".into())));
        assert!(!apply(&mut r, Edit::Remove(Rows::Params, 9)));
        assert_eq!(r.headers, [Param::new("", "x")]);
    }

    #[test]
    fn typing_in_the_url_fills_the_table() {
        let mut r = with_query("/a", &[("a", "1", true), ("x", "0", false)]);
        apply(&mut r, Edit::Add(Rows::Params));
        assert!(!apply(&mut r, Edit::Url("/b?a=1&q=é".into())));
        assert_eq!(r.url, "/b");
        // The empty row is not in the URL, and it stays.
        assert_eq!(
            r.query,
            with_query(
                "",
                &[
                    ("a", "1", true),
                    ("x", "0", false),
                    ("q", "é", true),
                    ("", "", true)
                ]
            )
            .query
        );
    }

    #[test]
    fn empty_rows_are_not_saved_and_are_no_edit() {
        let saved = with_query("/a", &[("a", "1", true)]);
        let mut r = saved.clone();
        apply(&mut r, Edit::Add(Rows::Params));
        apply(&mut r, Edit::Add(Rows::Headers));
        assert!(!is_edited(&r, &saved));
        assert_eq!(for_saving(r.clone()), saved);
        apply(&mut r, Edit::Value(Rows::Headers, 0, "x".into()));
        assert!(is_edited(&r, &saved));
        apply(&mut r, Edit::Value(Rows::Headers, 0, String::new()));
        apply(
            &mut r,
            Edit::Method(Method::try_from("POST".to_owned()).unwrap()),
        );
        assert!(is_edited(&r, &saved));
    }

    #[test]
    fn variables_that_resolve_are_told_apart() {
        let mut decls = VariableDecls::default();
        decls.insert("base", Variable::Value("http://{{host}}".into()));
        decls.insert("host", Variable::Value("h".into()));
        decls.insert("broken", Variable::Value("{{nowhere}}".into()));
        decls.insert("loop", Variable::Value("{{loop}}".into()));
        decls.insert("token", Variable::Secret(SecretRef { env: None }));
        let mut c = collection(vec![folder(
            "users",
            None,
            vec![entry("get.toml", request("Get", "GET", "/"), b"")],
        )]);
        c.file.variables = decls;
        if let crate::model::Item::Folder(users) = &mut c.items[0] {
            users.file.variables = Variables::from_iter([("id", "{{host}}-1")]);
        }
        let cli = Variables::default();
        let scope = Scope::new(&c, None, &cli).unwrap();
        let (scope, _) = scope.for_request("users/get.toml").unwrap();
        let known = Resolvable::new(&scope);
        let text = "{{base}}/{{id}}/{{broken}}/{{loop}}/{{token}}/{{other}}/\\{{base}}";
        let spans: Vec<_> = known
            .spans(text)
            .into_iter()
            .map(|span| (&text[span.range], span.resolved))
            .collect();
        assert_eq!(
            spans,
            [
                ("{{base}}", true),
                ("{{id}}", true),
                ("{{broken}}", false),
                ("{{loop}}", false),
                ("{{token}}", true),
                ("{{other}}", false),
            ]
        );
        assert!(!Resolvable::default().spans("{{base}}")[0].resolved);
    }
}
