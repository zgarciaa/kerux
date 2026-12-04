//! The `Storage` trait and the rules of spec v1 that any implementation
//! applies when it builds a [`Collection`]: display order
//! ([spec](../../../docs/collection-format.md#order)) and the portability of
//! file paths ([spec](../../../docs/collection-format.md#file-paths)).
//! Reading the files is the implementation's job (`kerux-storage` for
//! collection folders); this module does no I/O.

use std::collections::HashMap;
use std::fmt;
use std::path::PathBuf;

use crate::model::{Body, Collection, FileError, Item, PartContent, Request, Warning};

/// Loads collections. Calls block on file I/O: run them on the engine
/// thread or a background executor, never on the UI thread.
pub trait Storage: Send + Sync {
    /// Loads the collection at `path`: the folder that holds
    /// `collection.toml`, or that file itself.
    ///
    /// A request, folder or environment file that does not load is part of
    /// the result ([`Item::Broken`], [`Collection::broken_environments`]);
    /// only a collection that cannot be opened at all is an error.
    fn open(&self, path: &std::path::Path) -> Result<Collection, OpenError>;
}

/// Why a collection could not be opened.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OpenError {
    /// `path` (or its `collection.toml`) does not exist.
    NotFound { path: PathBuf },
    /// `path` exists but holds no `collection.toml`.
    NotACollection { path: PathBuf },
    /// `path` could not be read.
    Io { path: PathBuf, message: String },
    /// `collection.toml` does not load.
    Invalid(FileError),
    /// `collection.toml` has a `version` above the one this build reads.
    /// Nothing else was read.
    NewerVersion { version: i64, supported: u32 },
}

impl fmt::Display for OpenError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            OpenError::NotFound { path } => write!(f, "{}: not found", path.display()),
            OpenError::NotACollection { path } => write!(
                f,
                "{}: not a Kerux collection (no collection.toml)",
                path.display()
            ),
            OpenError::Io { path, message } => write!(f, "{}: {message}", path.display()),
            OpenError::Invalid(err) => err.fmt(f),
            OpenError::NewerVersion { version, supported } => write!(
                f,
                "the collection uses format version {version}, and this Kerux reads up to \
                 version {supported}: update Kerux to open it"
            ),
        }
    }
}

impl std::error::Error for OpenError {}

/// Puts a folder's entries in display order: those its `order` list names,
/// in that order, then the rest sorted by name on disk (byte order of the
/// UTF-8 name, folders and requests mixed). Names in the list with no entry,
/// and repeated names, are ignored.
pub fn arrange(order: &[String], items: Vec<Item>) -> Vec<Item> {
    let mut slots: Vec<Option<Item>> = items.into_iter().map(Some).collect();
    let by_name: HashMap<String, usize> = slots
        .iter()
        .enumerate()
        .map(|(i, item)| (item.as_ref().map(Item::order_name).unwrap_or_default(), i))
        .collect();
    let mut out = Vec::with_capacity(slots.len());
    for name in order {
        if let Some(item) = by_name.get(name).and_then(|&i| slots[i].take()) {
            out.push(item);
        }
    }
    let mut rest: Vec<Item> = slots.into_iter().flatten().collect();
    rest.sort_by(|a, b| a.disk_name().cmp(b.disk_name()));
    out.extend(rest);
    out
}

/// What makes a file path of a request non-portable, if anything: it is
/// absolute, it leaves the collection folder, or it uses `\` as the
/// separator. Variables in it are not resolved, so `{{dir}}/a.csv` passes.
pub fn path_problem(path: &str) -> Option<&'static str> {
    let bytes = path.as_bytes();
    let drive = bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':';
    if path.starts_with(['/', '\\']) || drive {
        return Some("is absolute");
    }
    if path.contains('\\') {
        return Some("uses `\\` instead of `/` as the separator");
    }
    let mut depth = 0usize;
    for segment in path.split('/') {
        match segment {
            "" | "." => {}
            ".." if depth == 0 => return Some("leaves the collection folder"),
            ".." => depth -= 1,
            _ => depth += 1,
        }
    }
    None
}

/// Warnings for the file paths a request sends (a `file` body, the file
/// parts of a multipart body, disabled ones included): paths that make the
/// collection non-portable. `file` is the request's path in the collection.
pub fn request_warnings(file: &str, request: &Request) -> Vec<Warning> {
    let paths: Vec<(&str, &str)> = match &request.body {
        Some(Body::File { path, .. }) => vec![("body `path`", path)],
        Some(Body::Multipart { parts }) => parts
            .iter()
            .filter_map(|part| match &part.content {
                PartContent::File(path) => Some(("part `file`", path.as_str())),
                PartContent::Text(_) => None,
            })
            .collect(),
        _ => Vec::new(),
    };
    paths
        .into_iter()
        .filter_map(|(what, path)| {
            path_problem(path).map(|problem| {
                Warning::new(
                    file,
                    format!(
                        "{what} \"{path}\" {problem}: the collection will not work on \
                         another machine; use a path relative to the collection folder, \
                         with `/`"
                    ),
                )
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{
        Auth, BrokenEntry, EntryKind, Folder, FolderFile, Method, Part, RequestEntry, Variables,
    };

    fn request(body: Option<Body>) -> Request {
        Request {
            name: "R".into(),
            description: None,
            method: Method::try_from("POST".to_owned()).unwrap(),
            url: "http://x/".into(),
            query: Vec::new(),
            headers: Vec::new(),
            variables: Variables::default(),
            auth: Auth::Inherit,
            body,
            asserts: Vec::new(),
        }
    }

    fn req(name: &str) -> Item {
        Item::Request(RequestEntry {
            file_name: name.into(),
            request: request(None),
        })
    }

    fn dir(name: &str) -> Item {
        Item::Folder(Folder {
            dir_name: name.into(),
            file: FolderFile::default(),
            items: Vec::new(),
        })
    }

    fn broken(kind: EntryKind, name: &str) -> Item {
        Item::Broken(BrokenEntry {
            kind,
            name: name.into(),
            error: FileError::new(name, "bad"),
        })
    }

    fn names(items: &[Item]) -> Vec<String> {
        items.iter().map(Item::order_name).collect()
    }

    fn order(names: &[&str]) -> Vec<String> {
        names.iter().map(|&n| n.to_owned()).collect()
    }

    #[test]
    fn listed_entries_come_first_in_list_order() {
        let items = vec![req("a.toml"), dir("users"), req("b.toml"), dir("admin")];
        let arranged = arrange(&order(&["b.toml", "users/", "a.toml", "admin/"]), items);
        assert_eq!(names(&arranged), ["b.toml", "users/", "a.toml", "admin/"]);
    }

    #[test]
    fn unlisted_entries_follow_sorted_by_name_on_disk() {
        // `users` sorts before `users-old.toml` by its name on disk, though
        // `users/` would sort after it.
        let items = vec![
            req("users-old.toml"),
            req("z.toml"),
            dir("users"),
            req("B.toml"),
            req("a.toml"),
            req("é.toml"),
        ];
        let arranged = arrange(&order(&["z.toml"]), items);
        assert_eq!(
            names(&arranged),
            [
                "z.toml",
                "B.toml",
                "a.toml",
                "users/",
                "users-old.toml",
                "é.toml"
            ]
        );
    }

    #[test]
    fn missing_repeated_and_mistyped_names_are_ignored() {
        let items = vec![req("a.toml"), dir("users")];
        let arranged = arrange(
            &order(&["gone.toml", "users/", "users/", "a.toml", "a.toml", "users"]),
            items,
        );
        assert_eq!(names(&arranged), ["users/", "a.toml"]);
        // `users` without the slash does not name the folder.
        let arranged = arrange(
            &order(&["users", "a.toml"]),
            vec![dir("users"), req("a.toml")],
        );
        assert_eq!(names(&arranged), ["a.toml", "users/"]);
    }

    #[test]
    fn broken_entries_keep_their_place() {
        let items = vec![
            broken(EntryKind::Request, "bad.toml"),
            req("a.toml"),
            broken(EntryKind::Folder, "users"),
        ];
        let arranged = arrange(&order(&["users/", "a.toml"]), items);
        assert_eq!(names(&arranged), ["users/", "a.toml", "bad.toml"]);
        let arranged = arrange(
            &[],
            vec![req("c.toml"), broken(EntryKind::Request, "b.toml")],
        );
        assert_eq!(names(&arranged), ["b.toml", "c.toml"]);
    }

    #[test]
    fn non_portable_paths() {
        for ok in [
            "files/report.csv",
            "./files/report.csv",
            "a/../files/report.csv",
            "{{dir}}/report.csv",
            "report.csv",
            "files//x",
        ] {
            assert_eq!(path_problem(ok), None, "{ok}");
        }
        for (path, problem) in [
            ("/etc/passwd", "is absolute"),
            ("C:/Users/report.csv", "is absolute"),
            ("c:report.csv", "is absolute"),
            ("\\\\server\\share\\x", "is absolute"),
            (
                "files\\report.csv",
                "uses `\\` instead of `/` as the separator",
            ),
            ("../shared/report.csv", "leaves the collection folder"),
            ("files/../../x", "leaves the collection folder"),
            ("..", "leaves the collection folder"),
        ] {
            assert_eq!(path_problem(path), Some(problem), "{path}");
        }
    }

    #[test]
    fn requests_warn_about_every_path_they_send() {
        let file = |path: &str| {
            request(Some(Body::File {
                path: path.into(),
                content_type: None,
            }))
        };
        assert!(request_warnings("a.toml", &file("files/a.csv")).is_empty());
        let warnings = request_warnings("users/a.toml", &file("/tmp/a.csv"));
        assert_eq!(warnings.len(), 1);
        assert_eq!(warnings[0].path, "users/a.toml");
        assert!(
            warnings[0]
                .message
                .starts_with("body `path` \"/tmp/a.csv\" is absolute"),
            "{}",
            warnings[0].message
        );

        let part = |content: PartContent, enabled: bool| Part {
            name: "p".into(),
            content,
            content_type: None,
            enabled,
        };
        let multipart = request(Some(Body::Multipart {
            parts: vec![
                part(PartContent::Text("../not-a-path".into()), true),
                part(PartContent::File("files/ok.csv".into()), true),
                part(PartContent::File("../a.csv".into()), true),
                part(PartContent::File("D:\\b.csv".into()), false),
            ],
        }));
        let warnings = request_warnings("m.toml", &multipart);
        let messages: Vec<&str> = warnings.iter().map(|w| w.message.as_str()).collect();
        assert_eq!(messages.len(), 2, "{messages:?}");
        assert!(messages[0].starts_with("part `file` \"../a.csv\" leaves the collection folder"));
        assert!(messages[1].starts_with("part `file` \"D:\\b.csv\" is absolute"));
        assert!(request_warnings("j.toml", &request(None)).is_empty());
    }

    #[test]
    fn open_errors_say_what_to_do() {
        let newer = OpenError::NewerVersion {
            version: 2,
            supported: 1,
        };
        assert_eq!(
            newer.to_string(),
            "the collection uses format version 2, and this Kerux reads up to version 1: \
             update Kerux to open it"
        );
        let invalid = OpenError::Invalid(FileError::at("collection.toml", "x", 0, "bad"));
        assert_eq!(invalid.to_string(), "collection.toml:1:1: bad");
    }
}
