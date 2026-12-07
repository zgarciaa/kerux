//! `examples/basic/` follows spec v1 (`docs/collection-format.md`) and
//! survives a parse and a write with `toml_edit` byte for byte (Phase 0,
//! milestone 7). The reader and writer of Phase 1 start from these files.

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

use toml_edit::{DocumentMut, Item, Value};

fn basic() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/basic")
}

/// Every `.toml` file under `dir`, skipping directories that start with `.`.
fn toml_files(dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut entries: Vec<_> = fs::read_dir(dir)
        .unwrap_or_else(|err| panic!("{}: {err}", dir.display()))
        .map(|entry| entry.unwrap().path())
        .collect();
    entries.sort();
    for path in entries {
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        if path.is_dir() {
            if !name.starts_with('.') {
                out.extend(toml_files(&path));
            }
        } else if name.ends_with(".toml") {
            out.push(path);
        }
    }
    out
}

/// Replaces a string value, keeping the whitespace around it, as an editor
/// that saves one field does.
fn set_str(value: &mut Value, new: &str) {
    let decor = value.decor().clone();
    *value = Value::from(new);
    *value.decor_mut() = decor;
}

fn read(path: &Path) -> String {
    fs::read_to_string(path).unwrap_or_else(|err| panic!("{}: {err}", path.display()))
}

fn parse(path: &Path) -> DocumentMut {
    read(path)
        .parse()
        .unwrap_or_else(|err| panic!("{}: {err}", path.display()))
}

/// The top-level keys of a document, in file order.
fn keys(doc: &DocumentMut) -> Vec<String> {
    doc.iter().map(|(key, _)| key.to_owned()).collect()
}

fn string<'a>(doc: &'a DocumentMut, key: &str, path: &Path) -> &'a str {
    doc.get(key)
        .and_then(Item::as_str)
        .unwrap_or_else(|| panic!("{}: `{key}` is not a string", path.display()))
}

/// The spec's key order for a file kind: `keys` must follow it.
fn assert_key_order(path: &Path, keys: &[String], spec: &[&str]) {
    let positions: Vec<usize> = keys
        .iter()
        .map(|key| {
            spec.iter()
                .position(|s| s == key)
                .unwrap_or_else(|| panic!("{}: key `{key}` is not in the spec", path.display()))
        })
        .collect();
    assert!(
        positions.windows(2).all(|w| w[0] < w[1]),
        "{}: keys {keys:?} are not in the spec's order {spec:?}",
        path.display()
    );
}

const COLLECTION_KEYS: &[&str] = &[
    "version",
    "id",
    "name",
    "description",
    "order",
    "variables",
    "auth",
    "scripts",
];
const FOLDER_KEYS: &[&str] = &[
    "name",
    "description",
    "order",
    "variables",
    "auth",
    "scripts",
];
const REQUEST_KEYS: &[&str] = &[
    "name",
    "description",
    "method",
    "url",
    "query",
    "headers",
    "variables",
    "auth",
    "body",
    "scripts",
    "asserts",
];
const ENVIRONMENT_KEYS: &[&str] = &["name", "variables"];

#[test]
fn every_file_round_trips_byte_for_byte() {
    let files = toml_files(&basic());
    assert!(files.len() >= 9, "examples/basic has {} files", files.len());
    for path in files {
        let text = read(&path);
        assert!(!text.contains('\r'), "{}: CRLF", path.display());
        assert!(
            text.ends_with('\n') && !text.ends_with("\n\n"),
            "{}: must end with one newline",
            path.display()
        );
        let doc = parse(&path);
        assert_eq!(doc.to_string(), text, "{}", path.display());
    }
}

#[test]
fn a_value_change_is_a_one_line_diff() {
    // What saving from the GUI does (Phase 1 milestone 6): edit the parsed
    // document. Comments and every other line stay as they were.
    let path = basic().join("get-items.toml");
    let before = read(&path);
    let mut doc = parse(&path);
    let page = doc["query"].as_array_mut().unwrap().get_mut(0).unwrap();
    let page = page.as_inline_table_mut().unwrap();
    set_str(page.get_mut("value").unwrap(), "3");
    let after = doc.to_string();
    let changed: Vec<(&str, &str)> = before
        .lines()
        .zip(after.lines())
        .filter(|(a, b)| a != b)
        .collect();
    assert_eq!(before.lines().count(), after.lines().count());
    assert_eq!(
        changed,
        [(
            r#"  { name = "page", value = "2" },"#,
            r#"  { name = "page", value = "3" },"#
        )]
    );

    let path = basic().join("collection.toml");
    let before = read(&path);
    let mut doc = parse(&path);
    set_str(
        doc["variables"]["base_url"].as_value_mut().unwrap(),
        "http://localhost:9000",
    );
    let after = doc.to_string();
    assert!(
        after.starts_with("# The fixture collection"),
        "comment lost"
    );
    assert!(
        after.contains("# Inherited by every request"),
        "comment lost"
    );
    assert_eq!(
        before
            .lines()
            .zip(after.lines())
            .filter(|(a, b)| a != b)
            .count(),
        1
    );
}

#[test]
fn the_files_follow_the_spec_layout() {
    let root = basic();
    let collection_path = root.join("collection.toml");
    let collection = parse(&collection_path);
    assert_key_order(&collection_path, &keys(&collection), COLLECTION_KEYS);
    assert_eq!(collection["version"].as_integer(), Some(1));
    let id = string(&collection, "id", &collection_path);
    assert!(
        id.len() == 36
            && id.chars().enumerate().all(|(i, c)| match i {
                8 | 13 | 18 | 23 => c == '-',
                _ => c.is_ascii_hexdigit() && !c.is_ascii_uppercase(),
            }),
        "id `{id}` is not a lowercase hyphenated UUID"
    );
    string(&collection, "name", &collection_path);

    for path in toml_files(&root.join("environments")) {
        let doc = parse(&path);
        assert_key_order(&path, &keys(&doc), ENVIRONMENT_KEYS);
        string(&doc, "name", &path);
    }

    let mut requests = 0;
    check_folder(&root, &collection, true, &mut requests);
    assert!(requests >= 5, "{requests} requests");
}

/// Checks a folder's metadata and requests, then its subfolders: the
/// `order` list names exactly the entries on disk.
fn check_folder(dir: &Path, meta: &DocumentMut, top: bool, requests: &mut usize) {
    let meta_name = if top {
        "collection.toml"
    } else {
        "folder.toml"
    };
    let mut on_disk = BTreeSet::new();
    for entry in fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        if path.is_dir() {
            if name.starts_with('.') || (top && name == "environments") {
                continue;
            }
            if !toml_files(&path).is_empty() {
                on_disk.insert(format!("{name}/"));
                let folder_meta = path.join("folder.toml");
                let doc = if folder_meta.is_file() {
                    let doc = parse(&folder_meta);
                    assert_key_order(&folder_meta, &keys(&doc), FOLDER_KEYS);
                    doc
                } else {
                    DocumentMut::new()
                };
                check_folder(&path, &doc, false, requests);
            }
        } else if name.ends_with(".toml") && name != meta_name {
            on_disk.insert(name);
            let doc = parse(&path);
            assert_key_order(&path, &keys(&doc), REQUEST_KEYS);
            for key in ["name", "method", "url"] {
                string(&doc, key, &path);
            }
            *requests += 1;
        }
    }
    let order: BTreeSet<String> = meta
        .get("order")
        .and_then(Item::as_array)
        .map(|order| {
            order
                .iter()
                .map(|v| v.as_str().expect("order entries are strings").to_owned())
                .collect()
        })
        .unwrap_or_default();
    assert_eq!(order, on_disk, "{}: order vs files", dir.display());
}
