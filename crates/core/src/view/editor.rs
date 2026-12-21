//! The request editor: the edits it makes to a request (method, URL, the
//! params and headers tables, the body, the auth) and which of the `{{variables}}` it
//! shows resolve.
//!
//! The editor holds a whole [`Request`]; what it does not edit yet
//! (asserts) comes from the file and goes back to it unchanged. Switching
//! the body's kind is [`super::body::switch`], and the auth's
//! [`super::auth::switch`].

use std::collections::HashSet;
use std::ops::Range;

use crate::model::{Auth, Body, Method, Param, Part, PartContent, Request, SecretRef, Sensitive};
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
    /// The fields of a `form` body; none when the body is another kind.
    Form,
    /// The parts of a `multipart` body; none when the body is another kind.
    Parts,
}

/// What a table shows of one row.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Cells<'a> {
    pub name: &'a str,
    /// A file part's path.
    pub value: &'a str,
    pub enabled: bool,
    /// A file part: its value is a path.
    pub file: bool,
}

impl Cells<'_> {
    /// Added and never filled: not shown in the URL, not saved, not an
    /// edit.
    pub fn is_blank(&self) -> bool {
        self.name.is_empty() && self.value.is_empty()
    }
}

/// A row of a table, whatever its type.
trait Row {
    fn blank() -> Self;
    fn cells(&self) -> Cells<'_>;
    fn name_mut(&mut self) -> &mut String;
    fn value_mut(&mut self) -> &mut String;
    fn enabled_mut(&mut self) -> &mut bool;
}

impl Row for Param {
    fn blank() -> Self {
        Param::new("", "")
    }

    fn cells(&self) -> Cells<'_> {
        Cells {
            name: &self.name,
            value: &self.value,
            enabled: self.enabled,
            file: false,
        }
    }

    fn name_mut(&mut self) -> &mut String {
        &mut self.name
    }

    fn value_mut(&mut self) -> &mut String {
        &mut self.value
    }

    fn enabled_mut(&mut self) -> &mut bool {
        &mut self.enabled
    }
}

impl Row for Part {
    fn blank() -> Self {
        Part {
            name: String::new(),
            content: PartContent::Text(String::new()),
            content_type: None,
            enabled: true,
        }
    }

    fn cells(&self) -> Cells<'_> {
        let (value, file) = match &self.content {
            PartContent::Text(value) => (value, false),
            PartContent::File(path) => (path, true),
        };
        Cells {
            name: &self.name,
            value,
            enabled: self.enabled,
            file,
        }
    }

    fn name_mut(&mut self) -> &mut String {
        &mut self.name
    }

    fn value_mut(&mut self) -> &mut String {
        match &mut self.content {
            PartContent::Text(value) | PartContent::File(value) => value,
        }
    }

    fn enabled_mut(&mut self) -> &mut bool {
        &mut self.enabled
    }
}

impl Rows {
    /// The rows of `request`, as cells.
    pub fn cells(self, request: &Request) -> Vec<Cells<'_>> {
        fn all<R: Row>(rows: &[R]) -> Vec<Cells<'_>> {
            rows.iter().map(Row::cells).collect()
        }
        match (self, &request.body) {
            (Rows::Params, _) => all(&request.query),
            (Rows::Headers, _) => all(&request.headers),
            (Rows::Form, Some(Body::Form { fields })) => all(fields),
            (Rows::Parts, Some(Body::Multipart { parts })) => all(parts),
            (Rows::Form | Rows::Parts, _) => Vec::new(),
        }
    }

    /// How many rows `request` has.
    pub fn len(self, request: &Request) -> usize {
        self.cells(request).len()
    }

    /// How many rows of `request` are filled in.
    pub fn filled(self, request: &Request) -> usize {
        self.cells(request)
            .iter()
            .filter(|cells| !cells.is_blank())
            .count()
    }
}

/// One change the editor makes to its request.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Edit {
    Method(Method),
    /// The URL as typed: its query becomes the params ([`query::split_url`]).
    Url(String),
    Name(Rows, usize, String),
    /// For a file part, its path.
    Value(Rows, usize, String),
    Enabled(Rows, usize, bool),
    /// An empty, enabled row at the end; a text part.
    Add(Rows),
    Remove(Rows, usize),
    /// The row at `from` goes to `to`, its index once moved.
    Move {
        rows: Rows,
        from: usize,
        to: usize,
    },
    /// Whether a part sends a file (its value is the path) or text. The
    /// value stays as it is.
    PartFile(usize, bool),
    /// The text of a JSON, XML or text body.
    Content(String),
    /// The path of a `file` body.
    Path(String),
    Auth(Auth),
}

/// Applies `edit` to `request`. Returns whether the URL the editor shows
/// ([`editor_url`]) may have changed, so that it is shown again; never for
/// [`Edit::Url`], which the user is typing. An edit of a row that is not
/// there, or of a body of another kind, changes nothing.
pub fn apply(request: &mut Request, edit: Edit) -> bool {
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
        Edit::Name(rows, ..)
        | Edit::Value(rows, ..)
        | Edit::Enabled(rows, ..)
        | Edit::Add(rows)
        | Edit::Remove(rows, _)
        | Edit::Move { rows, .. } => {
            let shown = match (rows, &mut request.body) {
                (Rows::Params, _) => apply_row(&mut request.query, edit),
                (Rows::Headers, _) => apply_row(&mut request.headers, edit),
                (Rows::Form, Some(Body::Form { fields })) => apply_row(fields, edit),
                (Rows::Parts, Some(Body::Multipart { parts })) => apply_row(parts, edit),
                (Rows::Form | Rows::Parts, _) => false,
            };
            rows == Rows::Params && shown
        }
        Edit::PartFile(index, file) => {
            if let Some(Body::Multipart { parts }) = &mut request.body
                && let Some(part) = parts.get_mut(index)
            {
                let value = std::mem::take(part.value_mut());
                part.content = if file {
                    PartContent::File(value)
                } else {
                    PartContent::Text(value)
                };
            }
            false
        }
        Edit::Content(text) => {
            if let Some(
                Body::Json { content } | Body::Xml { content } | Body::Text { content, .. },
            ) = &mut request.body
            {
                *content = text;
            }
            false
        }
        Edit::Path(text) => {
            if let Some(Body::File { path, .. }) = &mut request.body {
                *path = text;
            }
            false
        }
        Edit::Auth(auth) => {
            request.auth = auth;
            false
        }
    }
}

/// Applies a row edit to `list`. Returns whether a row that shows (enabled
/// and filled in) changed.
fn apply_row<R: Row>(list: &mut Vec<R>, edit: Edit) -> bool {
    let shows = |row: &R| row.cells().enabled && !row.cells().is_blank();
    match edit {
        Edit::Name(_, index, name) => match list.get_mut(index) {
            Some(row) if row.cells().name != name => {
                *row.name_mut() = name;
                row.cells().enabled
            }
            _ => false,
        },
        Edit::Value(_, index, value) => match list.get_mut(index) {
            Some(row) if row.cells().value != value => {
                *row.value_mut() = value;
                row.cells().enabled
            }
            _ => false,
        },
        Edit::Enabled(_, index, enabled) => match list.get_mut(index) {
            Some(row) if row.cells().enabled != enabled => {
                *row.enabled_mut() = enabled;
                !row.cells().is_blank()
            }
            _ => false,
        },
        Edit::Add(_) => {
            list.push(R::blank());
            false
        }
        Edit::Remove(_, index) => {
            if index >= list.len() {
                return false;
            }
            shows(&list.remove(index))
        }
        Edit::Move { from, to, .. } => {
            if from >= list.len() || to >= list.len() || from == to {
                return false;
            }
            let row = list.remove(from);
            let shown = shows(&row);
            list.insert(to, row);
            shown
        }
        _ => false,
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
    match &mut request.body {
        Some(Body::Form { fields }) => fields.retain(|row| !is_empty(row)),
        Some(Body::Multipart { parts }) => parts.retain(|part| !part.cells().is_blank()),
        _ => {}
    }
    request
}

/// Whether the editor's `request` differs from the `saved` one, rows still
/// empty aside. The name does not count: the tree renames requests, not
/// the editor. Nothing is copied, so a large body costs one comparison.
pub fn is_edited(request: &Request, saved: &Request) -> bool {
    fn rows<R: Row + PartialEq>(a: &[R], b: &[R]) -> bool {
        let filled = |rows: &[R]| -> Vec<usize> {
            (0..rows.len())
                .filter(|&i| !rows[i].cells().is_blank())
                .collect()
        };
        let (a_rows, b_rows) = (filled(a), filled(b));
        a_rows.len() != b_rows.len() || a_rows.iter().zip(&b_rows).any(|(&i, &j)| a[i] != b[j])
    }
    let body = match (&request.body, &saved.body) {
        (Some(Body::Form { fields: a }), Some(Body::Form { fields: b })) => rows(a, b),
        (Some(Body::Multipart { parts: a }), Some(Body::Multipart { parts: b })) => rows(a, b),
        (a, b) => a != b,
    };
    let Request {
        name: _,
        description,
        method,
        url,
        query,
        headers,
        variables,
        auth,
        body: _,
        scripts,
        asserts,
    } = request;
    body || rows(query, &saved.query)
        || rows(headers, &saved.headers)
        || *description != saved.description
        || *method != saved.method
        || *url != saved.url
        || *variables != saved.variables
        || *auth != saved.auth
        || *scripts != saved.scripts
        || *asserts != saved.asserts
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

    #[test]
    fn body_rows_are_edited_like_the_others() {
        use crate::view::body::{Kept, Kind, switch};
        let saved = request("R", "POST", "/a");
        let mut r = saved.clone();
        let mut kept = Kept::default();
        // No form yet: its rows are not there.
        assert!(!apply(&mut r, Edit::Add(Rows::Form)));
        assert_eq!(Rows::Form.len(&r), 0);

        switch(&mut r, &mut kept, Kind::Form);
        apply(&mut r, Edit::Add(Rows::Form));
        // A form with a blank row saves as an empty form, and is an edit
        // since the body's kind changed.
        assert!(is_edited(&r, &saved));
        assert_eq!(
            for_saving(r.clone()).body,
            Some(Body::Form { fields: vec![] })
        );
        // Form rows never touch the URL.
        assert!(!apply(&mut r, Edit::Name(Rows::Form, 0, "a".into())));
        assert!(!apply(&mut r, Edit::Value(Rows::Form, 0, "1".into())));
        assert_eq!(Rows::Form.filled(&r), 1);

        switch(&mut r, &mut kept, Kind::Multipart);
        apply(&mut r, Edit::Add(Rows::Parts));
        apply(&mut r, Edit::Add(Rows::Parts));
        apply(&mut r, Edit::Name(Rows::Parts, 0, "report".into()));
        apply(&mut r, Edit::PartFile(0, true));
        apply(&mut r, Edit::Value(Rows::Parts, 0, "files/r.csv".into()));
        assert_eq!(
            Rows::Parts.cells(&r)[0],
            Cells {
                name: "report",
                value: "files/r.csv",
                enabled: true,
                file: true
            }
        );
        apply(
            &mut r,
            Edit::Move {
                rows: Rows::Parts,
                from: 0,
                to: 1,
            },
        );
        let Some(Body::Multipart { parts }) = for_saving(r.clone()).body else {
            panic!("a multipart body");
        };
        assert_eq!(parts.len(), 1);
        assert_eq!(parts[0].content, PartContent::File("files/r.csv".into()));
        // Back to text, the value stays.
        apply(&mut r, Edit::PartFile(1, false));
        assert!(!Rows::Parts.cells(&r)[1].file);
        assert_eq!(Rows::Parts.cells(&r)[1].value, "files/r.csv");
        // Content and path edits apply to their kinds only.
        apply(&mut r, Edit::Content("x".into()));
        apply(&mut r, Edit::Path("y".into()));
        assert_eq!(Rows::Parts.filled(&r), 1);

        switch(&mut r, &mut kept, Kind::File);
        apply(&mut r, Edit::Path("data.bin".into()));
        apply(&mut r, Edit::Content("x".into()));
        assert_eq!(
            r.body,
            Some(Body::File {
                path: "data.bin".into(),
                content_type: None
            })
        );
        switch(&mut r, &mut kept, Kind::Json);
        apply(&mut r, Edit::Content("{}".into()));
        assert_eq!(crate::view::body::content(r.body.as_ref()), Some("{}"));
    }

    #[test]
    fn blank_body_rows_are_no_edit() {
        let mut saved = request("R", "POST", "/a");
        saved.body = Some(Body::Form {
            fields: vec![Param::new("a", "1")],
        });
        let mut r = saved.clone();
        apply(&mut r, Edit::Add(Rows::Form));
        assert!(!is_edited(&r, &saved));
        apply(&mut r, Edit::Value(Rows::Form, 1, "x".into()));
        assert!(is_edited(&r, &saved));
        apply(&mut r, Edit::Remove(Rows::Form, 1));
        assert!(!is_edited(&r, &saved));
        apply(&mut r, Edit::Enabled(Rows::Form, 0, false));
        assert!(is_edited(&r, &saved));

        let mut saved = request("R", "POST", "/a");
        saved.body = Some(Body::Json {
            content: "{}".into(),
        });
        let mut r = saved.clone();
        apply(&mut r, Edit::Content("{}\n".into()));
        assert!(is_edited(&r, &saved));
        apply(&mut r, Edit::Content("{}".into()));
        assert!(!is_edited(&r, &saved));
        r.description = Some("d".into());
        assert!(is_edited(&r, &saved));
    }
}
