//! `FolderStorage::open` (Phase 1, milestone 5): `examples/basic` loads as
//! the spec describes it; a file that does not load is marked broken with
//! its path, line and column while the rest loads; files the spec does not
//! name are ignored; a newer collection is refused.
//!
//! Fixtures other than `examples/` are written at test time under Cargo's
//! temporary directory (`.git` cannot be committed inside the repo).

use std::fs;
use std::path::{Path, PathBuf};

use kerux_core::Storage;
use kerux_core::model::{Collection, EntryKind, FileError, Item, Position};
use kerux_core::storage::OpenError;
use kerux_storage::FolderStorage;

const ID: &str = "0b6f6a3e-5d2c-4f1e-9a7b-3c8d2e1f4a50";

fn basic() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/basic")
}

/// A fresh, empty directory for one test.
fn scratch(test: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join("open")
        .join(test);
    if dir.exists() {
        fs::remove_dir_all(&dir).unwrap();
    }
    fs::create_dir_all(&dir).unwrap();
    dir
}

/// Writes `files` (path, contents) under `dir`, creating directories.
fn write(dir: &Path, files: &[(&str, &str)]) {
    for (path, text) in files {
        let path = dir.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }
}

fn collection_toml(order: &[&str]) -> String {
    let mut text = format!("version = 1\nid = \"{ID}\"\nname = \"Fixture\"\n");
    if !order.is_empty() {
        text.push_str("order = [\n");
        for name in order {
            text.push_str(&format!("  \"{name}\",\n"));
        }
        text.push_str("]\n");
    }
    text
}

fn request_toml(name: &str) -> String {
    format!("name = \"{name}\"\nmethod = \"GET\"\nurl = \"http://127.0.0.1:8787/echo\"\n")
}

fn open(dir: &Path) -> Collection {
    FolderStorage
        .open(dir)
        .unwrap_or_else(|err| panic!("{}: {err}", dir.display()))
}

/// The tree, one entry per line: indent, name in an `order` list, display
/// name (`!` and the error for a broken entry).
fn outline(collection: &Collection) -> String {
    fn walk(items: &[Item], depth: usize, out: &mut String) {
        for item in items {
            let indent = "  ".repeat(depth);
            match item {
                Item::Request(entry) => {
                    out.push_str(&format!(
                        "{indent}{} {}\n",
                        entry.file_name, entry.request.name
                    ));
                }
                Item::Folder(folder) => {
                    out.push_str(&format!("{indent}{}/ {}\n", folder.dir_name, folder.name()));
                    walk(&folder.items, depth + 1, out);
                }
                Item::Broken(entry) => {
                    out.push_str(&format!(
                        "{indent}{} ! {}\n",
                        item.order_name(),
                        entry.error
                    ));
                }
            }
        }
    }
    let mut out = String::new();
    walk(&collection.items, 0, &mut out);
    out
}

fn errors(collection: &Collection) -> Vec<String> {
    collection.errors().iter().map(|e| e.to_string()).collect()
}

#[test]
fn examples_basic_loads_as_the_spec_describes_it() {
    let collection = open(&basic());
    assert_eq!(collection.file.name, "Basic");
    assert_eq!(
        outline(&collection),
        "\
get-items.toml Get items
users/ Users
  create-user.toml Create user
  upload-report.toml Upload report
  log-in.toml Log in
  delete-user.toml Delete user
admin/ Admin
  import-items.toml Import items
  send-note.toml Send note
  update-settings.toml Update settings
  upload-archive.toml Upload archive
"
    );
    let environments: Vec<(&str, &str)> = collection
        .environments
        .iter()
        .map(|(stem, env)| (stem.as_str(), env.file.name.as_str()))
        .collect();
    assert_eq!(environments, [("ci", "CI"), ("local", "Local")]);
    assert!(collection.errors().is_empty(), "{:?}", errors(&collection));
    assert!(collection.warnings.is_empty(), "{:?}", collection.warnings);
    // README.md and files/ are not part of the tree.
    assert_eq!(collection.requests().len(), 9);

    // Opening by the collection file gives the same collection.
    assert_eq!(open(&basic().join("collection.toml")), collection);
}

#[test]
fn a_malformed_request_is_marked_broken_and_the_rest_loads() {
    let dir = scratch("malformed");
    write(
        &dir,
        &[
            (
                "collection.toml",
                &collection_toml(&["good.toml", "bad.toml", "users/"]),
            ),
            ("good.toml", &request_toml("Good")),
            // Line 3: a string without quotes.
            (
                "bad.toml",
                "name = \"Bad\"\nmethod = \"GET\"\nurl = http://x/\n",
            ),
            ("users/ok.toml", &request_toml("Ok")),
            // Line 2: a key the spec does not know.
            (
                "users/typo.toml",
                "name = \"Typo\"\nmethd = \"GET\"\nurl = \"http://x/\"\n",
            ),
            // Line 4: a rule the model checks (one subject per assert).
            (
                "users/rule.toml",
                "name = \"Rule\"\nmethod = \"GET\"\nurl = \"http://x/\"\n[[asserts]]\nstatus = 200\nmax_duration_ms = 5\n",
            ),
        ],
    );
    let collection = open(&dir);
    let errors = collection.errors();
    let found: Vec<(&str, Option<Position>)> = errors
        .iter()
        .map(|e| (e.path.as_str(), e.position))
        .collect();
    assert_eq!(
        found,
        [
            ("bad.toml", Some(Position { line: 3, column: 7 })),
            ("users/rule.toml", Some(Position { line: 4, column: 1 })),
            ("users/typo.toml", Some(Position { line: 2, column: 1 })),
        ],
        "{:#?}",
        errors
    );
    assert!(
        errors[2].message.contains("unknown field `methd`"),
        "{}",
        errors[2]
    );
    assert!(
        errors[1].message.contains("an assert has one subject"),
        "{}",
        errors[1]
    );

    // The broken files keep their place; everything else loaded.
    let tree = outline(&collection);
    let lines: Vec<&str> = tree.lines().collect();
    assert_eq!(lines[0], "good.toml Good");
    assert!(lines[1].starts_with("bad.toml ! bad.toml:3:7: "), "{tree}");
    assert_eq!(lines[2], "users/ users");
    assert_eq!(lines[3], "  ok.toml Ok");
    assert!(
        lines[4].starts_with("  rule.toml ! users/rule.toml:4:1: "),
        "{tree}"
    );
    assert!(
        lines[5].starts_with("  typo.toml ! users/typo.toml:2:1: "),
        "{tree}"
    );
    assert_eq!(lines.len(), 6, "{tree}");
    let paths: Vec<String> = collection.requests().into_iter().map(|(p, _)| p).collect();
    assert_eq!(paths, ["good.toml", "users/ok.toml"]);
    assert!(collection.request("bad.toml").is_none());
}

#[test]
fn files_the_spec_does_not_name_are_ignored() {
    let dir = scratch("ignored");
    write(
        &dir,
        &[
            ("collection.toml", &collection_toml(&[])),
            ("README.md", "# Not a request\n"),
            ("get.toml", &request_toml("Get")),
            ("notes.txt", "not toml"),
            (".git/config.toml", "[core]\nbare = false\n"),
            (".git/refs/heads/main", "0000\n"),
            (".vscode/settings.toml", "not = \"a request\"\n"),
            ("files/report.csv", "a,b\n1,2\n"),
            ("files/nested/data.json", "{}\n"),
            ("docs/README.md", "# Docs\n"),
            ("environments/README.md", "# Environments\n"),
            ("environments/old/stale.toml", "not an environment\n"),
            ("environments/local.toml", "name = \"Local\"\n"),
            // Below the top level, `environments/` is a folder like any other,
            // and `collection.toml` a request.
            ("users/environments/list.toml", &request_toml("List")),
            ("users/collection.toml", &request_toml("Collection")),
            ("users/.hidden/x.toml", "not loaded"),
        ],
    );
    fs::create_dir_all(dir.join("empty/deeper")).unwrap();
    let collection = open(&dir);
    assert_eq!(
        outline(&collection),
        "\
get.toml Get
users/ users
  collection.toml Collection
  environments/ environments
    list.toml List
"
    );
    assert!(collection.errors().is_empty(), "{:?}", errors(&collection));
    assert!(collection.warnings.is_empty(), "{:?}", collection.warnings);
    assert_eq!(collection.environments.len(), 1);
}

#[test]
fn order_lists_and_folders_without_a_folder_file() {
    let dir = scratch("order");
    write(
        &dir,
        &[
            // `gone.toml` is not on disk; `c.toml` and `b/` are not listed.
            (
                "collection.toml",
                &collection_toml(&["z/", "gone.toml", "a.toml"]),
            ),
            ("a.toml", &request_toml("A")),
            ("c.toml", &request_toml("C")),
            (
                "z/folder.toml",
                "name = \"Zeta\"\norder = [\n  \"2.toml\",\n]\n",
            ),
            ("z/1.toml", &request_toml("One")),
            ("z/2.toml", &request_toml("Two")),
            // No folder.toml: named after its directory, sorted by file name.
            ("b/y.toml", &request_toml("Y")),
            ("b/x.toml", &request_toml("X")),
        ],
    );
    assert_eq!(
        outline(&open(&dir)),
        "\
z/ Zeta
  2.toml Two
  1.toml One
a.toml A
b/ b
  x.toml X
  y.toml Y
c.toml C
"
    );
}

#[test]
fn a_broken_folder_file_breaks_only_that_folder() {
    let dir = scratch("broken-folder");
    write(
        &dir,
        &[
            ("collection.toml", &collection_toml(&["bad/", "good/"])),
            ("bad/folder.toml", "name = \"Bad\"\nnmae = \"typo\"\n"),
            ("bad/r.toml", &request_toml("Hidden")),
            ("good/r.toml", &request_toml("Shown")),
        ],
    );
    let collection = open(&dir);
    let Item::Broken(bad) = &collection.items[0] else {
        panic!("bad/ is broken: {}", outline(&collection));
    };
    assert_eq!(bad.kind, EntryKind::Folder);
    assert_eq!(bad.name, "bad");
    assert_eq!(bad.error.path, "bad/folder.toml");
    assert_eq!(bad.error.position, Some(Position { line: 2, column: 1 }));
    // Its requests would resolve without the folder's variables and auth:
    // they are not loaded.
    assert!(collection.request("bad/r.toml").is_none());
    let paths: Vec<String> = collection.requests().into_iter().map(|(p, _)| p).collect();
    assert_eq!(paths, ["good/r.toml"]);
}

#[test]
fn a_broken_environment_is_listed_apart() {
    let dir = scratch("broken-environment");
    write(
        &dir,
        &[
            ("collection.toml", &collection_toml(&[])),
            ("environments/local.toml", "name = \"Local\"\n"),
            (
                "environments/ci.toml",
                "name = \"CI\"\n\n[variables]\nport = 8787\n",
            ),
        ],
    );
    let collection = open(&dir);
    assert_eq!(
        collection.environments.keys().collect::<Vec<_>>(),
        ["local"]
    );
    let ci = &collection.broken_environments["ci"];
    assert_eq!(ci.path, "environments/ci.toml");
    assert_eq!(ci.position.map(|p| p.line), Some(4));
    assert_eq!(errors(&collection).len(), 1);
}

#[test]
fn a_newer_collection_is_refused_before_anything_else() {
    let dir = scratch("newer");
    write(
        &dir,
        &[
            // A newer version may add keys this build does not know.
            (
                "collection.toml",
                &format!("version = 2\nid = \"{ID}\"\nname = \"Next\"\nnew_key = true\n"),
            ),
            ("bad.toml", "not toml at all"),
        ],
    );
    assert_eq!(
        FolderStorage.open(&dir).unwrap_err(),
        OpenError::NewerVersion {
            version: 2,
            supported: 1
        }
    );

    write(
        &dir,
        &[(
            "collection.toml",
            &format!("id = \"{ID}\"\nname = \"Zero\"\nversion = 0\n"),
        )],
    );
    let OpenError::Invalid(err) = FolderStorage.open(&dir).unwrap_err() else {
        panic!("version 0 is invalid");
    };
    assert_eq!(
        err.to_string(),
        "collection.toml:3:11: `version` starts at 1, found 0"
    );
}

#[test]
fn what_is_not_a_collection() {
    let dir = scratch("not-a-collection");
    write(&dir, &[("request.toml", &request_toml("R"))]);
    assert_eq!(
        FolderStorage.open(&dir).unwrap_err(),
        OpenError::NotACollection { path: dir.clone() }
    );
    let file = dir.join("request.toml");
    assert_eq!(
        FolderStorage.open(&file).unwrap_err(),
        OpenError::NotACollection { path: file }
    );
    let missing = dir.join("missing");
    assert_eq!(
        FolderStorage.open(&missing).unwrap_err(),
        OpenError::NotFound { path: missing }
    );

    write(
        &dir,
        &[("collection.toml", "version = 1\nname = \"No id\"\n")],
    );
    let err = FolderStorage.open(&dir).unwrap_err();
    let OpenError::Invalid(FileError { path, message, .. }) = &err else {
        panic!("{err:?}");
    };
    assert_eq!(path, "collection.toml");
    assert!(message.contains("missing field `id`"), "{message}");
}

#[test]
fn crlf_files_load_and_report_lines() {
    let dir = scratch("crlf");
    let crlf = |text: &str| text.replace('\n', "\r\n");
    write(
        &dir,
        &[
            ("collection.toml", &crlf(&collection_toml(&["a.toml"]))),
            ("a.toml", &crlf(&request_toml("A"))),
            ("b.toml", &crlf("name = \"B\"\nmethod = \"GET\"\nurl = 1\n")),
        ],
    );
    let collection = open(&dir);
    assert_eq!(collection.request("a.toml").unwrap().name, "A");
    assert_eq!(
        collection.errors()[0].position,
        Some(Position { line: 3, column: 7 })
    );
}

#[test]
fn a_file_that_is_not_utf8_is_broken_at_the_first_bad_byte() {
    let dir = scratch("utf8");
    write(&dir, &[("collection.toml", &collection_toml(&[]))]);
    fs::write(
        dir.join("latin1.toml"),
        b"name = \"Sesi\xf3n\"\nmethod = \"GET\"\n",
    )
    .unwrap();
    let collection = open(&dir);
    let errors = collection.errors();
    assert_eq!(errors.len(), 1);
    assert_eq!(
        errors[0].to_string(),
        "latin1.toml:1:13: not UTF-8: collection files are UTF-8 text"
    );
}

#[test]
fn non_portable_file_paths_load_with_a_warning() {
    let dir = scratch("paths");
    let file_body = |path: &str| {
        format!(
            "name = \"Upload\"\nmethod = \"POST\"\nurl = \"http://x/\"\n\n[body]\ntype = \"file\"\npath = \"{path}\"\n"
        )
    };
    write(
        &dir,
        &[
            ("collection.toml", &collection_toml(&[])),
            ("ok.toml", &file_body("files/a.csv")),
            ("up.toml", &file_body("../shared/a.csv")),
            ("abs/abs.toml", &file_body("/tmp/a.csv")),
        ],
    );
    let collection = open(&dir);
    assert!(collection.errors().is_empty());
    assert_eq!(collection.requests().len(), 3);
    let warnings: Vec<String> = collection.warnings.iter().map(|w| w.to_string()).collect();
    assert_eq!(warnings.len(), 2, "{warnings:#?}");
    assert!(
        warnings[0].starts_with("abs/abs.toml: warning: body `path` \"/tmp/a.csv\" is absolute"),
        "{}",
        warnings[0]
    );
    assert!(
        warnings[1].starts_with(
            "up.toml: warning: body `path` \"../shared/a.csv\" leaves the collection folder"
        ),
        "{}",
        warnings[1]
    );
}

#[test]
fn credentials_in_plain_text_load_with_a_warning() {
    let dir = scratch("plain-text");
    let auth = "
[auth]
type = \"bearer\"
token = \"hunter2\"
";
    let request = "name = \"R\"
method = \"GET\"
url = \"http://x/\"
";
    write(
        &dir,
        &[
            ("collection.toml", &(collection_toml(&[]) + auth)),
            (
                "a/folder.toml",
                &format!(
                    "name = \"A\"
{auth}"
                ),
            ),
            ("a/inherits.toml", request),
            ("b.toml", &format!("{request}{auth}")),
        ],
    );
    let warnings: Vec<String> = open(&dir).warnings.iter().map(|w| w.to_string()).collect();
    assert_eq!(warnings.len(), 3, "{warnings:#?}");
    for (warning, path) in warnings
        .iter()
        .zip(["a/folder.toml", "b.toml", "collection.toml"])
    {
        let start = format!("{path}: warning: the auth's `token` is in plain text");
        assert!(warning.starts_with(&start), "{warning}");
        assert!(!warning.contains("hunter2"), "{warning}");
    }
}

#[test]
fn the_generated_collection_of_perf_bench_loads_whole() {
    let dir = scratch("generated");
    xtask::fixtures::collection(&dir.join("c"), 1000).unwrap();
    let collection = open(&dir.join("c"));
    assert!(collection.errors().is_empty(), "{:?}", errors(&collection));
    assert!(collection.warnings.is_empty());
    let requests = collection.requests();
    assert_eq!(requests.len(), 1000);
    // Folders in their listed order, each in reverse file-name order.
    assert_eq!(requests[0].0, "area-01/request-0050.toml");
    assert_eq!(requests[999].0, "area-20/request-0951.toml");
    // Generating again replaces the collection; another folder is refused.
    xtask::fixtures::collection(&dir.join("c"), 10).unwrap();
    assert_eq!(open(&dir.join("c")).requests().len(), 10);
    fs::create_dir_all(dir.join("other")).unwrap();
    fs::write(dir.join("other/keep.txt"), "mine").unwrap();
    assert!(xtask::fixtures::collection(&dir.join("other"), 10).is_err());
    assert!(dir.join("other/keep.txt").is_file());
}

#[test]
fn the_nested_collection_of_perf_bench_loads_whole() {
    let dir = scratch("nested");
    xtask::fixtures::nested(&dir.join("c"), 500).unwrap();
    let collection = open(&dir.join("c"));
    assert!(collection.errors().is_empty(), "{:?}", errors(&collection));
    assert!(collection.warnings.is_empty());
    let requests = collection.requests();
    assert_eq!(requests.len(), 500);
    // Every request is inside three folders.
    assert!(
        requests
            .iter()
            .all(|(path, _)| path.matches('/').count() == 3)
    );
}
