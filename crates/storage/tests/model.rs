//! `kerux-core`'s collection model against spec v1 (Phase 1, milestone 3):
//!
//! - every file in `examples/` deserializes into the model, which rejects
//!   unknown keys;
//! - every key, type and field the spec's tables name is used somewhere in
//!   `examples/`, so a field of the spec with no counterpart in the model
//!   fails the first point;
//! - every TOML example in the spec deserializes into the model;
//! - a file that breaks a rule of the spec is refused, with its line.
//!
//! The model has no I/O, so these tests live with the TOML crate, here.

use std::collections::BTreeSet;
use std::fmt::Debug;
use std::fs;
use std::path::{Path, PathBuf};

use kerux_core::model::{
    ApiKeyLocation, Assert, Auth, Body, CollectionFile, Environment, FolderFile, JsonCheck, Number,
    PartContent, Request, SPEC_VERSION, Scripts, SecretRef, StatusMatch, Variable, VariableDecls,
};
use serde::de::DeserializeOwned;
use toml::{Table, Value};

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn read(path: &Path) -> String {
    fs::read_to_string(path).unwrap_or_else(|err| panic!("{}: {err}", path.display()))
}

fn parse<T: DeserializeOwned>(path: &Path) -> T {
    toml::from_str(&read(path)).unwrap_or_else(|err| panic!("{}: {err}", path.display()))
}

/// The files of the collections in `examples/`, by kind.
#[derive(Default)]
struct Files {
    collections: Vec<PathBuf>,
    folders: Vec<PathBuf>,
    requests: Vec<PathBuf>,
    environments: Vec<PathBuf>,
}

impl Files {
    fn load() -> Files {
        let mut files = Files::default();
        let examples = root().join("examples");
        for entry in fs::read_dir(&examples).unwrap() {
            let dir = entry.unwrap().path();
            if dir.join("collection.toml").is_file() {
                files.collections.push(dir.join("collection.toml"));
                let envs = dir.join("environments");
                if envs.is_dir() {
                    files.environments.extend(tomls(&envs));
                }
                files.walk(&dir, true);
            }
        }
        assert!(!files.collections.is_empty(), "no collection in examples/");
        files
    }

    fn walk(&mut self, dir: &Path, top: bool) {
        let mut entries: Vec<PathBuf> = fs::read_dir(dir)
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .collect();
        entries.sort();
        for path in entries {
            let name = path.file_name().unwrap().to_string_lossy().into_owned();
            if path.is_dir() {
                if !name.starts_with('.') && !(top && name == "environments") {
                    self.walk(&path, false);
                }
            } else if name.ends_with(".toml") {
                match (top, name.as_str()) {
                    (true, "collection.toml") => {}
                    (false, "folder.toml") => self.folders.push(path),
                    _ => self.requests.push(path),
                }
            }
        }
    }
}

fn tomls(dir: &Path) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = fs::read_dir(dir)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.extension().is_some_and(|ext| ext == "toml"))
        .collect();
    out.sort();
    out
}

fn tables(paths: &[PathBuf]) -> Vec<Table> {
    paths.iter().map(|path| parse::<Table>(path)).collect()
}

#[test]
fn every_example_file_deserializes_into_the_model() {
    let files = Files::load();
    for path in &files.collections {
        let file: CollectionFile = parse(path);
        assert!(file.version <= SPEC_VERSION, "{}", path.display());
    }
    for path in &files.folders {
        parse::<FolderFile>(path);
    }
    for path in &files.requests {
        parse::<Request>(path);
    }
    for path in &files.environments {
        parse::<Environment>(path);
    }
    assert!(
        files.requests.len() >= 9,
        "{} requests",
        files.requests.len()
    );
}

#[test]
fn examples_basic_reads_as_the_spec_describes_it() {
    let basic = root().join("examples/basic");

    let collection: CollectionFile = parse(&basic.join("collection.toml"));
    assert_eq!(
        collection.id.as_str(),
        "0b6f6a3e-5d2c-4f1e-9a7b-3c8d2e1f4a50"
    );
    assert_eq!(collection.order, ["get-items.toml", "users/", "admin/"]);
    assert_eq!(
        collection.variables.get("base_url"),
        Some(&Variable::Value("http://127.0.0.1:8787".into()))
    );
    assert_eq!(
        collection.variables.get("api_key"),
        Some(&Variable::Secret(SecretRef::default()))
    );
    let Auth::Bearer { token } = &collection.auth else {
        panic!("collection auth: {:?}", collection.auth);
    };
    assert_eq!(token.expose(), "{{api_token}}");

    let ci: Environment = parse(&basic.join("environments/ci.toml"));
    assert_eq!(
        ci.variables.get("admin_password"),
        Some(&Variable::Secret(SecretRef {
            env: Some("CI_ADMIN_PASSWORD".into())
        }))
    );

    let users: FolderFile = parse(&basic.join("users/folder.toml"));
    assert_eq!(users.name.as_deref(), Some("Users"));
    assert_eq!(users.auth, Auth::Inherit);
    assert_eq!(users.variables.get("resource"), Some("users"));

    let admin: FolderFile = parse(&basic.join("admin/folder.toml"));
    assert!(matches!(
        admin.auth,
        Auth::ApiKey {
            location: ApiKeyLocation::Header,
            ..
        }
    ));

    let items: Request = parse(&basic.join("get-items.toml"));
    assert_eq!(items.method.as_str(), "GET");
    assert_eq!(items.query.len(), 3);
    assert!(!items.query[2].enabled);
    assert_eq!(items.auth, Auth::Inherit);
    assert_eq!(items.asserts[0], Assert::Status(StatusMatch::Code(200)));
    assert!(items.asserts.contains(&Assert::JsonPath {
        path: "$[0].score".into(),
        check: JsonCheck::Le(Number::Float(999.99)),
    }));
    assert_eq!(items.asserts.last(), Some(&Assert::MaxDuration { ms: 500 }));

    let create: Request = parse(&basic.join("users/create-user.toml"));
    let Some(Body::Json { content }) = &create.body else {
        panic!("create-user body: {:?}", create.body);
    };
    assert!(content.starts_with("{\n") && content.ends_with("}\n"));
    assert_eq!(
        create.asserts[0],
        Assert::Status(StatusMatch::OneOf(vec![200, 201]))
    );

    let upload: Request = parse(&basic.join("users/upload-report.toml"));
    let Some(Body::Multipart { parts }) = &upload.body else {
        panic!("upload-report body: {:?}", upload.body);
    };
    assert_eq!(
        parts[1].content,
        PartContent::File("files/report.csv".into())
    );
    assert!(!parts[2].enabled);
    assert_eq!(upload.asserts[0], Assert::Status(StatusMatch::Class(2)));

    let delete: Request = parse(&basic.join("users/delete-user.toml"));
    assert_eq!(delete.auth, Auth::None);
}

// --- The spec drives the coverage check -----------------------------------

/// The rows of the tables in the `## <title>` section of the spec, as cells.
fn spec_rows(spec: &str, title: &str) -> Vec<Vec<String>> {
    let heading = format!("## {title}\n");
    let start = spec
        .find(&heading)
        .unwrap_or_else(|| panic!("the spec has no section `{title}`"));
    let section = &spec[start + heading.len()..];
    let section = &section[..section.find("\n## ").unwrap_or(section.len())];
    let mut rows = Vec::new();
    let mut in_table = false;
    for line in section.lines() {
        if !line.starts_with('|') {
            in_table = false;
            continue;
        }
        if !in_table {
            // The header row; the separator row follows.
            in_table = true;
            continue;
        }
        if line.starts_with("|---") {
            continue;
        }
        rows.push(
            line.trim_matches('|')
                .split('|')
                .map(|cell| cell.trim().to_owned())
                .collect(),
        );
    }
    assert!(
        !rows.is_empty(),
        "the spec's section `{title}` has no table"
    );
    rows
}

/// The `code` spans of a cell.
fn spans(cell: &str) -> Vec<String> {
    cell.split('`')
        .skip(1)
        .step_by(2)
        .map(str::to_owned)
        .collect()
}

/// A key as the spec writes it in a table: `name`, `[variables]` or
/// `[[asserts]]`.
fn key(cell: &str) -> String {
    spans(cell)[0].trim_matches(['[', ']']).to_owned()
}

fn is_field(span: &str) -> bool {
    span.chars().all(|c| c.is_ascii_lowercase() || c == '_')
}

/// `"header"` → `header`; `None` for a span that is not a quoted value.
fn quoted(span: &str) -> Option<&str> {
    span.strip_prefix('"')?.strip_suffix('"')
}

fn all_keys(tables: &[Table]) -> BTreeSet<String> {
    tables.iter().flat_map(|t| t.keys().cloned()).collect()
}

/// The sub-tables `key` of every file (`[auth]`, `[body]`).
fn sub_tables<'a>(tables: &'a [Table], key: &str) -> Vec<&'a Table> {
    tables
        .iter()
        .filter_map(|t| t.get(key).and_then(Value::as_table))
        .collect()
}

/// The `[[asserts]]` blocks of every request file.
fn asserts(requests: &[Table]) -> Vec<&Table> {
    requests
        .iter()
        .filter_map(|t| t.get("asserts").and_then(Value::as_array))
        .flatten()
        .map(|v| v.as_table().unwrap())
        .collect()
}

#[test]
fn every_field_of_the_spec_is_used_by_examples() {
    let spec = read(&root().join("docs/collection-format.md"));
    let files = Files::load();
    let collections = tables(&files.collections);
    let folders = tables(&files.folders);
    let requests = tables(&files.requests);
    let environments = tables(&files.environments);
    let mut missing = Vec::new();

    for (title, files) in [
        ("Collection file", &collections),
        ("Folder file", &folders),
        ("Request file", &requests),
        ("Environment file", &environments),
    ] {
        let used = all_keys(files);
        for row in spec_rows(&spec, title) {
            let key = key(&row[0]);
            if !used.contains(&key) {
                missing.push(format!("{title}: key `{key}`"));
            }
        }
    }

    // `[body]`: one row per type, its fields in the second column.
    let bodies = sub_tables(&requests, "body");
    for row in spec_rows(&spec, "Body") {
        let kind = key(&row[0]);
        let kind = kind.as_str();
        let of_kind: Vec<&&Table> = bodies
            .iter()
            .filter(|b| b.get("type").and_then(Value::as_str) == Some(kind))
            .collect();
        if of_kind.is_empty() {
            missing.push(format!("Body: type `{kind}`"));
        }
        for field in spans(&row[1]).iter().filter(|s| is_field(s)) {
            if !of_kind.iter().any(|b| b.contains_key(field)) {
                missing.push(format!("Body: `{field}` of type `{kind}`"));
            }
        }
    }

    // `[auth]`: as `[body]`, and quoted values (`"header"`) must be used.
    let all_files: Vec<Table> = [&collections, &folders, &requests]
        .into_iter()
        .flatten()
        .cloned()
        .collect();
    let auths = sub_tables(&all_files, "auth");
    for row in spec_rows(&spec, "Auth") {
        let kind = key(&row[0]);
        let kind = kind.as_str();
        let of_kind: Vec<&&Table> = auths
            .iter()
            .filter(|a| a.get("type").and_then(Value::as_str) == Some(kind))
            .collect();
        if of_kind.is_empty() {
            missing.push(format!("Auth: type `{kind}`"));
        }
        for span in spans(&row[1]) {
            if is_field(&span) && !of_kind.iter().any(|a| a.contains_key(&span)) {
                missing.push(format!("Auth: `{span}` of type `{kind}`"));
            }
            if let Some(value) = quoted(&span)
                && !of_kind
                    .iter()
                    .any(|a| a.values().any(|v| v.as_str() == Some(value)))
            {
                missing.push(format!("Auth: value \"{value}\" of type `{kind}`"));
            }
        }
    }

    let used = all_keys(
        &sub_tables(&all_files, "scripts")
            .into_iter()
            .cloned()
            .collect::<Vec<_>>(),
    );
    for row in spec_rows(&spec, "Scripts") {
        let key = key(&row[0]);
        if !used.contains(&key) {
            missing.push(format!("Scripts: `{key}`"));
        }
    }

    // `[[asserts]]`: each subject in each of its forms, with each check it
    // takes, and the quoted examples (`"2xx"`, `"200-299"`).
    let blocks = asserts(&requests);
    for row in spec_rows(&spec, "Asserts") {
        let subject_span = &spans(&row[0])[0];
        let (subject, form) = subject_span.split_once(" = ").unwrap();
        let with_subject: Vec<&&Table> = blocks
            .iter()
            .filter(|b| match b.get(subject) {
                Some(Value::Integer(_)) => form.starts_with('<'),
                Some(Value::Array(_)) => form.starts_with('['),
                Some(Value::String(_)) => form.starts_with('"'),
                _ => false,
            })
            .collect();
        if with_subject.is_empty() {
            missing.push(format!("Asserts: `{subject_span}`"));
        }
        for span in spans(&row[1]) {
            if is_field(&span) && !with_subject.iter().any(|b| b.contains_key(&span)) {
                missing.push(format!("Asserts: `{subject}` with `{span}`"));
            }
            if let Some(value) = quoted(&span)
                && !with_subject
                    .iter()
                    .any(|b| b.get(subject).and_then(Value::as_str) == Some(value))
            {
                missing.push(format!("Asserts: `{subject} = \"{value}\"`"));
            }
        }
    }

    // Fields the spec defines in prose rather than in a table: params
    // (`enabled`), parts and secret declarations.
    let params: Vec<&Table> = requests
        .iter()
        .flat_map(|t| {
            let body_fields = t.get("body").and_then(|b| b.get("fields"));
            [t.get("query"), t.get("headers"), body_fields]
        })
        .flatten()
        .filter_map(Value::as_array)
        .flatten()
        .filter_map(Value::as_table)
        .collect();
    let parts: Vec<&Table> = bodies
        .iter()
        .filter_map(|b| b.get("parts").and_then(Value::as_array))
        .flatten()
        .filter_map(Value::as_table)
        .collect();
    let secrets: Vec<&Table> = [&collections, &environments]
        .into_iter()
        .flatten()
        .filter_map(|t| t.get("variables").and_then(Value::as_table))
        .flat_map(|vars| vars.values())
        .filter_map(Value::as_table)
        .collect();
    for (what, tables, fields) in [
        ("param", &params, &["name", "value", "enabled"][..]),
        (
            "part",
            &parts,
            &["name", "value", "file", "content_type", "enabled"][..],
        ),
        ("secret", &secrets, &["secret", "env"][..]),
    ] {
        for field in fields {
            if !tables.iter().any(|t| t.contains_key(*field)) {
                missing.push(format!("{what}: `{field}`"));
            }
        }
    }

    assert!(
        missing.is_empty(),
        "parts of the spec that examples/ never uses (add them to a collection \
         there, and to the model):\n  {}",
        missing.join("\n  ")
    );
}

#[test]
fn every_toml_example_in_the_spec_deserializes() {
    let spec = read(&root().join("docs/collection-format.md"));
    let blocks: Vec<&str> = spec
        .split("```toml\n")
        .skip(1)
        .map(|rest| &rest[..rest.find("```").unwrap()])
        .collect();
    assert!(blocks.len() >= 10, "{} TOML examples", blocks.len());
    for block in blocks {
        let table: Table = toml::from_str(block).unwrap_or_else(|err| panic!("{err}\n{block}"));
        let keys: BTreeSet<&str> = table.keys().map(String::as_str).collect();
        let whole = |keys_of_kind: &[&str]| keys.iter().all(|k| keys_of_kind.contains(k));
        let result = if keys.contains("version") {
            check::<CollectionFile>(block)
        } else if keys.contains("method") {
            check::<Request>(block)
        } else if keys.contains("name") && whole(&["name", "variables"]) {
            check::<Environment>(block)
        } else if keys.contains("name") || keys.contains("description") {
            check::<FolderFile>(block)
        } else {
            // A fragment: each table on its own.
            table
                .into_iter()
                .try_for_each(|(key, value)| match key.as_str() {
                    "order" => value.try_into::<Vec<String>>().map(drop),
                    "variables" => value.try_into::<VariableDecls>().map(drop),
                    "auth" => value.try_into::<Auth>().map(drop),
                    "body" => value.try_into::<Body>().map(drop),
                    "scripts" => value.try_into::<Scripts>().map(drop),
                    "asserts" => value.try_into::<Vec<Assert>>().map(drop),
                    other => panic!("unexpected key `{other}` in:\n{block}"),
                })
        };
        if let Err(err) = result {
            panic!("{err}\n{block}");
        }
    }
}

fn check<T: DeserializeOwned>(text: &str) -> Result<(), toml::de::Error> {
    toml::from_str::<T>(text).map(drop)
}

// --- Rules the model enforces ----------------------------------------------

/// The error of loading `text` as a `T`; panics if it loads.
fn refused<T: DeserializeOwned + Debug>(text: &str) -> String {
    match toml::from_str::<T>(text) {
        Ok(value) => panic!("loaded, should be refused:\n{text}\n{value:?}"),
        Err(err) => err.to_string(),
    }
}

fn assert_refused<T: DeserializeOwned + Debug>(text: &str, why: &str) {
    let err = refused::<T>(text);
    assert!(err.contains(why), "expected `{why}` in:\n{err}");
}

const REQUEST: &str = "name = \"r\"\nmethod = \"GET\"\nurl = \"http://x\"\n";
const COLLECTION: &str =
    "version = 1\nid = \"0b6f6a3e-5d2c-4f1e-9a7b-3c8d2e1f4a50\"\nname = \"c\"\n";

fn request(extra: &str) -> String {
    format!("{REQUEST}{extra}")
}

#[test]
fn unknown_keys_are_refused_in_every_file_kind() {
    assert_refused::<Request>(&request("timeout = 5\n"), "unknown field `timeout`");
    assert_refused::<CollectionFile>(&format!("{COLLECTION}color = \"red\"\n"), "unknown field");
    assert_refused::<FolderFile>("name = \"f\"\nicon = \"x\"\n", "unknown field `icon`");
    assert_refused::<Environment>("name = \"e\"\nactive = true\n", "unknown field `active`");
    assert_refused::<Request>(
        &request("query = [{ name = \"a\", value = \"b\", secret = true }]\n"),
        "unknown field `secret`",
    );
    assert_refused::<Request>(
        &request("[body]\ntype = \"json\"\ncontent = \"{}\"\nindent = 2\n"),
        "unknown field `indent`",
    );
    assert_refused::<Request>(
        &request("[[asserts]]\nstatus = 200\nretries = 3\n"),
        "unknown field `retries`",
    );
}

#[test]
fn errors_name_the_line() {
    // The bad table starts on line 5.
    let err = refused::<Request>(&request("\n[auth]\ntype = \"bearer\"\n"));
    assert!(err.contains("line 5"), "{err}");
    assert!(err.contains("needs `token`"), "{err}");
    let err = refused::<Request>(&request("method = \"PUT\"\n"));
    assert!(err.contains("line 4"), "{err}");
}

#[test]
fn required_keys_and_types() {
    assert_refused::<Request>("name = \"r\"\nurl = \"u\"\n", "missing field `method`");
    assert_refused::<Request>(
        "name = \"r\"\nmethod = \"GE T\"\nurl = \"u\"\n",
        "not an HTTP method token",
    );
    assert_refused::<CollectionFile>(
        "version = 1\nid = \"0B6F6A3E-5D2C-4F1E-9A7B-3C8D2E1F4A50\"\nname = \"c\"\n",
        "not a collection id",
    );
    assert_refused::<CollectionFile>(
        "version = \"1\"\nid = \"0b6f6a3e-5d2c-4f1e-9a7b-3c8d2e1f4a50\"\nname = \"c\"\n",
        "invalid type",
    );
}

#[test]
fn auth_rules() {
    assert_refused::<Request>(
        &request("[auth]\ntype = \"oauth2\"\n"),
        "unknown variant `oauth2`",
    );
    assert_refused::<Request>(
        &request("[auth]\ntype = \"none\"\ntoken = \"x\"\n"),
        "`token` is not a field of auth type `none`",
    );
    assert_refused::<Request>(
        &request("[auth]\ntype = \"basic\"\nusername = \"ada\"\n"),
        "auth type `basic` needs `password`",
    );
    assert_refused::<Request>(
        &request("[auth]\ntype = \"api_key\"\nname = \"k\"\nvalue = \"v\"\nin = \"cookie\"\n"),
        "unknown variant `cookie`",
    );
    assert_refused::<CollectionFile>(
        &format!("{COLLECTION}\n[auth]\ntype = \"inherit\"\n"),
        "nothing to inherit",
    );
    // Defaults: `inherit` in folders and requests, `none` in the collection.
    let folder: FolderFile = toml::from_str("").unwrap();
    assert_eq!(folder.auth, Auth::Inherit);
    let collection: CollectionFile = toml::from_str(COLLECTION).unwrap();
    assert_eq!(collection.auth, Auth::None);
}

#[test]
fn body_rules() {
    assert_refused::<Request>(
        &request("[body]\ntype = \"json\"\nfields = []\ncontent = \"{}\"\n"),
        "`fields` is not a field of body type `json`",
    );
    assert_refused::<Request>(
        &request("[body]\ntype = \"file\"\ncontent_type = \"text/csv\"\n"),
        "body type `file` needs `path`",
    );
    assert_refused::<Request>(
        &request("[body]\ntype = \"yaml\"\n"),
        "unknown variant `yaml`",
    );
    assert_refused::<Request>(
        &request(
            "[body]\ntype = \"multipart\"\nparts = [{ name = \"a\", value = \"b\", file = \"c\" }]\n",
        ),
        "has both `value` and `file`",
    );
    assert_refused::<Request>(
        &request("[body]\ntype = \"multipart\"\nparts = [{ name = \"a\" }]\n"),
        "needs `value` (text) or `file`",
    );
    // Empty arrays are left out when written, so they load as empty.
    let form: Request = toml::from_str(&request("[body]\ntype = \"form\"\n")).unwrap();
    assert_eq!(form.body, Some(Body::Form { fields: Vec::new() }));
}

#[test]
fn variable_rules() {
    assert_refused::<Request>(
        &request("[variables]\ntoken = { secret = true }\n"),
        "secrets are declared in the collection file or an environment file",
    );
    assert_refused::<FolderFile>(
        "[variables]\ntoken = { secret = true }\n",
        "secrets are declared in the collection file",
    );
    assert_refused::<Request>(
        &request("[variables]\nsize = 42\n"),
        "write \"42\" with quotes",
    );
    assert_refused::<Environment>(
        "name = \"e\"\n[variables]\ndebug = true\n",
        "variable values are strings",
    );
    assert_refused::<Request>(
        &request("[variables]\n\"a b\" = \"x\"\n"),
        "`a b` is not a variable name",
    );
    assert_refused::<Environment>(
        "name = \"e\"\n[variables]\ntoken = { secret = false }\n",
        "declares nothing",
    );
    assert_refused::<Environment>(
        "name = \"e\"\n[variables]\ntoken = { secret = true, vault = \"v\" }\n",
        "unknown field `vault`",
    );
    assert_refused::<Environment>(
        "name = \"e\"\n[variables]\ntoken = { env = \"T\" }\n",
        "missing field `secret`",
    );
}

#[test]
fn assert_rules() {
    let cases = [
        ("equals = 1", "an assert needs a subject"),
        (
            "status = 200\nheader = \"A\"",
            "this one has `status` and `header`",
        ),
        (
            "status = 200\nequals = 200",
            "`status` takes no check; found `equals`",
        ),
        (
            "max_duration_ms = 5\nexists = true",
            "`max_duration_ms` takes no check",
        ),
        ("header = \"A\"", "`header` needs a check"),
        ("jsonpath = \"$.a\"", "`jsonpath` needs a check"),
        (
            "jsonpath = \"$.a\"\nequals = 1\ncontains = 1",
            "this one has `equals` and `contains`",
        ),
        (
            "header = \"A\"\ngt = 1",
            "`header` takes `exists`, `equals` or `contains`, not `gt`",
        ),
        (
            "header = \"A\"\nequals = 1",
            "a header is compared as a string",
        ),
        ("jsonpath = \"$.a\"\ngt = \"1\"", "`gt` compares numbers"),
        (
            "jsonpath = \"$.a\"\ntype = \"date\"",
            "unknown variant `date`",
        ),
        (
            "jsonpath = \"$.a\"\nmatches = \"x\"",
            "unknown field `matches`",
        ),
        ("status = 99", "99 is not an HTTP status"),
        ("status = 600", "600 is not an HTTP status"),
        ("status = [200, 1000]", "1000 is not an HTTP status"),
        ("status = []", "`status = []` matches no status"),
        ("status = \"2XX\"", "is not a status range"),
        ("status = \"300-200\"", "is not a status range"),
        ("max_duration_ms = -1", "invalid value"),
    ];
    for (block, why) in cases {
        assert_refused::<Request>(&request(&format!("[[asserts]]\n{block}\n")), why);
    }
}

#[test]
fn assert_values_compare_as_json() {
    let r: Request = toml::from_str(&request(
        "[[asserts]]\njsonpath = \"$.a\"\nequals = { id = 1, tags = [\"x\", 2.5, true] }\n",
    ))
    .unwrap();
    let Assert::JsonPath {
        check: JsonCheck::Equals(value),
        ..
    } = &r.asserts[0]
    else {
        panic!("{:?}", r.asserts);
    };
    let shown = format!("{value:?}");
    assert!(
        shown.contains("Integer(1)") && shown.contains("Float(2.5)"),
        "{shown}"
    );
}
