//! The `Storage` and `Trash` traits and the rules of spec v1 that any
//! implementation applies when it builds a [`Collection`]: display order
//! ([spec](../../../docs/collection-format.md#order)), the portability of
//! file paths ([spec](../../../docs/collection-format.md#file-paths)) and
//! credentials in plain text
//! ([spec](../../../docs/collection-format.md#auth)).
//! Reading and writing the files is the implementation's job
//! (`kerux-storage` for collection folders); this module does no I/O.
//! What to write, and when, is decided by [`crate::commands`].

use std::collections::HashMap;
use std::fmt;
use std::path::{Path, PathBuf};

use crate::model::{
    Auth, Body, Collection, CollectionFile, Environment, FileError, FolderFile, Item, PartContent,
    Request, Revision, Warning,
};
use crate::vars::{self, Piece};

/// Loads and writes collections. Calls block on file I/O: run them on the
/// engine thread or a background executor, never on the UI thread.
///
/// Paths other than `root` are relative to the collection folder, with `/`
/// separators and no trailing `/`: `users/create-user.toml`, `users`.
pub trait Storage: Send + Sync {
    /// Loads the collection at `path`: the folder that holds
    /// `collection.toml`, or that file itself.
    ///
    /// A request, folder or environment file that does not load is part of
    /// the result ([`Item::Broken`], [`Collection::broken_environments`]);
    /// only a collection that cannot be opened at all is an error.
    fn open(&self, path: &Path) -> Result<Collection, OpenError>;

    /// Writes `file` at `path`, atomically (a reader sees the old file or
    /// the new one, never a mix), and returns the new revision.
    ///
    /// An existing file is edited, not re-serialized: comments, blank lines
    /// and the order of the user's keys stay, and only values that changed
    /// are rewritten; a file whose contents do not change is not written.
    /// `expect` says what must be on disk first: a file that does not match
    /// is a [`WriteError::Conflict`] and nothing is written.
    fn write(
        &self,
        root: &Path,
        path: &str,
        file: FileRef<'_>,
        expect: Expect,
    ) -> Result<Revision, WriteError>;

    /// Checks that the file at `path` matches `expect`, writing nothing:
    /// [`WriteError::Conflict`] otherwise. Done before a delete.
    fn check(&self, root: &Path, path: &str, expect: Expect) -> Result<(), WriteError>;

    /// Renames or moves the file or directory `from` to `to`, whose parent
    /// directory exists. Never replaces anything: [`WriteError::Exists`]
    /// when `to` is taken (a change of case only is allowed).
    fn rename(&self, root: &Path, from: &str, to: &str) -> Result<(), WriteError>;

    /// Creates the directory `path`, whose parent exists:
    /// [`WriteError::Exists`] when the name is taken.
    fn create_dir(&self, root: &Path, path: &str) -> Result<(), WriteError>;

    /// Makes `root` ready for a new collection, creating it and its parents
    /// if they are missing. [`WriteError::Exists`] when it already holds
    /// something, which would become part of the collection. Names that
    /// start with `.` (`.git`) do not count.
    fn create_root(&self, root: &Path) -> Result<(), WriteError>;
}

/// Where deleted requests and folders go. `kerux-storage` deletes them for
/// good (tests, the CLI); the GUI moves them to the OS trash
/// ([Q21](../../../docs/open-questions.md#q21)).
pub trait Trash: Send + Sync {
    /// Removes the file or directory (with everything in it) at `path`.
    fn remove(&self, path: &Path) -> std::io::Result<()>;
}

/// The contents of a file of the collection, to be written.
#[derive(Clone, Copy, Debug)]
pub enum FileRef<'a> {
    Collection(&'a CollectionFile),
    Folder(&'a FolderFile),
    Request(&'a Request),
    Environment(&'a Environment),
}

/// What a write or a delete expects to find on disk.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Expect {
    /// No file: it is being created.
    New,
    /// The file as it was loaded or last written.
    Unchanged(Revision),
}

impl From<Option<Revision>> for Expect {
    /// `None` (the file was not there when it was loaded) is [`Expect::New`].
    fn from(revision: Option<Revision>) -> Self {
        revision.map_or(Expect::New, Expect::Unchanged)
    }
}

/// Why a write, rename or delete did not happen.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WriteError {
    /// The file changed on disk since it was loaded: edited, or removed.
    /// Nothing was overwritten; reload the collection to see the change.
    Conflict { path: String },
    /// The name is taken: a write with [`Expect::New`] found a file there,
    /// or a rename or new directory found its name used.
    Exists { path: String },
    /// The file system refused.
    Io { path: String, message: String },
}

impl fmt::Display for WriteError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            WriteError::Conflict { path } => write!(
                f,
                "{path}: changed on disk since it was loaded; reload the collection,                  nothing was overwritten"
            ),
            WriteError::Exists { path } => write!(f, "{path}: already exists"),
            WriteError::Io { path, message } => write!(f, "{path}: {message}"),
        }
    }
}

impl std::error::Error for WriteError {}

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

/// The file or directory at `path` (relative to `root`, with `/`
/// separators) as a path of the platform.
pub fn resolve(root: &Path, path: &str) -> PathBuf {
    let mut out = root.to_path_buf();
    out.extend(path.split('/').filter(|segment| !segment.is_empty()));
    out
}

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

/// The warning for a credential written in `auth` as text instead of as a
/// variable. An empty one is no credential. `file` is the path in the
/// collection of the file that holds `auth`.
pub fn auth_warning(file: &str, auth: &Auth) -> Option<Warning> {
    let (field, value) = match auth {
        Auth::Inherit | Auth::None => return None,
        Auth::Bearer { token } => ("token", token),
        Auth::Basic { password, .. } => ("password", password),
        Auth::ApiKey { value, .. } => ("value", value),
    };
    let has_variable = vars::parse(value.expose())
        .iter()
        .any(|(_, piece)| matches!(piece, Piece::Variable(_)));
    (!has_variable && !value.expose().is_empty()).then(|| {
        Warning::new(
            file,
            format!(
                "the auth's `{field}` is in plain text: anyone who can read the file can \
                 use it; declare a secret variable and write its `{{{{name}}}}` instead"
            ),
        )
    })
}

/// Warnings for a request: a credential in plain text ([`auth_warning`]),
/// and the file paths it sends (a `file` body, the file parts of a multipart
/// body, disabled ones included) that make the collection non-portable.
/// `file` is the request's path in the collection.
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
    let paths = paths.into_iter().filter_map(|(what, path)| {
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
    });
    auth_warning(file, &request.auth)
        .into_iter()
        .chain(paths)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{
        ApiKeyLocation, BrokenEntry, EntryKind, Folder, FolderFile, Method, Part, RequestEntry,
        Revision, Sensitive, Variables,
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
            scripts: Default::default(),
            asserts: Vec::new(),
        }
    }

    fn req(name: &str) -> Item {
        Item::Request(RequestEntry {
            file_name: name.into(),
            request: request(None),
            revision: Revision::of(b""),
        })
    }

    fn dir(name: &str) -> Item {
        Item::Folder(Folder {
            dir_name: name.into(),
            file: FolderFile::default(),
            revision: None,
            items: Vec::new(),
        })
    }

    fn broken(kind: EntryKind, name: &str) -> Item {
        Item::Broken(BrokenEntry {
            kind,
            name: name.into(),
            error: FileError::new(name, "bad"),
            revision: None,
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
    fn credentials_in_plain_text_are_warned_about() {
        let bearer = |text: &str| Auth::Bearer {
            token: Sensitive::new(text),
        };
        let basic = |text: &str| Auth::Basic {
            username: "ada".into(),
            password: Sensitive::new(text),
        };
        let api_key = |text: &str| Auth::ApiKey {
            name: "X-Api-Key".into(),
            value: Sensitive::new(text),
            location: ApiKeyLocation::Header,
        };
        // `\{{` is an escape, and `{{ name }}` is not a variable.
        for text in ["hunter2", "\\{{token}}", "{{ token }}"] {
            for (auth, field) in [
                (bearer(text), "`token`"),
                (basic(text), "`password`"),
                (api_key(text), "`value`"),
            ] {
                let warning = auth_warning("users/folder.toml", &auth).expect(text);
                assert_eq!(warning.path, "users/folder.toml");
                assert!(warning.message.contains(field), "{warning}");
                assert!(warning.message.contains("`{{name}}`"), "{warning}");
                assert!(!warning.message.contains(text), "{warning}");
            }
        }
        for text in ["{{token}}", "prefix-{{token}}", ""] {
            for auth in [bearer(text), basic(text), api_key(text)] {
                assert_eq!(auth_warning("a.toml", &auth), None, "{text}");
            }
        }
        for auth in [Auth::Inherit, Auth::None] {
            assert_eq!(auth_warning("a.toml", &auth), None);
        }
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
