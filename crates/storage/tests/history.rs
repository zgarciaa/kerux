//! The SQLite history (Phase 1, milestone 12): what an entry keeps, paged
//! and filtered lists, retention, migrations, and no secret in the file.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use kerux_core::history::{Entry, EntryId, Filter, StatusFilter, Summary};
use kerux_core::model::{Body, Param, Part, PartContent, Request, Variables};
use kerux_core::vars::{OnUnresolved, Scope, SecretChain};
use kerux_core::{
    BodyChunk, History, HttpError, HttpErrorKind, PreparedRequest, RequestBody, Response,
    ResponseSize, SendOptions, Storage, Timings, prepare_request,
};
use kerux_storage::{FolderStorage, OsKeychain, SqliteHistory, history_path};
use keyring_core::mock;
use rusqlite::Connection;

/// The database of one test, in a fresh folder that does not exist yet.
fn db(test: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join("history")
        .join(test);
    if dir.exists() {
        fs::remove_dir_all(&dir).unwrap();
    }
    dir.join("data/history.db")
}

fn open(path: &Path, max_entries: u32) -> SqliteHistory {
    SqliteHistory::open(path, max_entries).unwrap()
}

/// Every byte of the database and the files SQLite keeps next to it.
fn bytes_on_disk(path: &Path) -> Vec<u8> {
    fs::read_dir(path.parent().unwrap())
        .unwrap()
        .flat_map(|file| fs::read(file.unwrap().path()).unwrap())
        .collect()
}

fn contains(bytes: &[u8], text: &str) -> bool {
    bytes.windows(text.len()).any(|w| w == text.as_bytes())
}

fn at(seconds: u64) -> SystemTime {
    UNIX_EPOCH + Duration::from_secs(seconds)
}

fn ok(status: u16) -> Result<Response, HttpError> {
    Ok(Response {
        status,
        ..Response::default()
    })
}

fn record(history: &SqliteHistory, method: &str, url: &str, status: u16) {
    let request = PreparedRequest::new(method, url);
    history.record(Entry::new(&request, &ok(status), at(1)));
}

/// `GET /n` for each `n`, all `200`.
fn record_numbers(history: &SqliteHistory, numbers: std::ops::Range<u32>) {
    for n in numbers {
        record(history, "GET", &format!("/{n}"), 200);
    }
}

fn urls(page: &[Summary]) -> Vec<&str> {
    page.iter().map(|summary| summary.url.as_str()).collect()
}

#[test]
fn entries_round_trip_and_survive_reopening() {
    let path = db("round-trip");
    let mut request = PreparedRequest::new("POST", "http://api.test/ñ?a=1");
    request.headers = vec![
        ("Accept".into(), "*/*".into()),
        ("Content-Type".into(), "multipart/form-data".into()),
    ];
    request.body = RequestBody::from_chunks([
        BodyChunk::Bytes(b"--x\r\n\0\xff".to_vec()),
        BodyChunk::File("files/a b.png".into()),
        BodyChunk::Bytes(b"--x--".to_vec()),
    ]);
    let response = Response {
        status: 201,
        reason: "Created".into(),
        headers: vec![
            ("set-cookie".into(), "sid=abc; Max-Age=60".into()),
            ("X-Empty".into(), String::new()),
        ],
        body: b"\x1f\0binary".to_vec(),
        encoding: Some("zstd".into()),
        size: ResponseSize {
            headers: 120,
            wire: 8,
            decoded: 8,
        },
        timings: Timings {
            first_byte: Duration::from_micros(1_234),
            total: Duration::from_micros(5_678),
        },
        ..Response::default()
    };
    let answered = Entry::new(&request, &Ok(response), at(1_000));
    let error = HttpError::new(&request, HttpErrorKind::Timeout(Duration::from_secs(2)));
    let failed = Entry::new(&request, &Err(error), at(1_001));

    let history = open(&path, 10);
    history.record(answered.clone());
    history.record(failed.clone());
    // Dropping writes what is queued.
    drop(history);

    let history = open(&path, 10);
    let page = history.page(&Filter::default(), None, 10).unwrap();
    let shown: Vec<_> = page
        .iter()
        .map(|s| (s.sent_at, s.method.as_str(), s.status, s.total))
        .collect();
    assert_eq!(
        shown,
        [
            (at(1_001), "POST", None, None),
            (
                at(1_000),
                "POST",
                Some(201),
                Some(Duration::from_micros(5_678))
            ),
        ]
    );
    let kept = history.entry(page[1].id).unwrap().unwrap();
    assert_eq!(kept, answered);
    let cookies = kept.result.unwrap().cookies;
    assert_eq!(
        cookies[0].expires,
        Some(at(1_060) + Duration::from_micros(1_234))
    );
    assert_eq!(history.entry(page[0].id).unwrap(), Some(failed));
    assert_eq!(history.entry(EntryId(99)).unwrap(), None);
}

#[test]
fn pages_go_newest_first() {
    let history = open(&db("pages"), 100);
    record_numbers(&history, 0..7);
    let all = Filter::default();
    let mut before = None;
    let mut seen = Vec::new();
    loop {
        let page = history.page(&all, before, 3).unwrap();
        let Some(last) = page.last() else { break };
        before = Some(last.id);
        seen.push(urls(&page).join(" "));
        // New entries do not shift the next page.
        record(&history, "GET", "/new", 200);
    }
    assert_eq!(seen, ["/6 /5 /4", "/3 /2 /1", "/0"]);
}

#[test]
fn filters_by_url_method_and_status() {
    let history = open(&db("filters"), 100);
    record(&history, "GET", "http://api.test/Users?q=50%_x", 200);
    record(&history, "POST", "http://api.test/users", 404);
    record(&history, "GET", "http://api.test/orders", 418);
    let request = PreparedRequest::new("GET", "http://down.test/users");
    let error = HttpError::new(&request, HttpErrorKind::Cancelled);
    history.record(Entry::new(&request, &Err(error), at(1)));

    let ids = |url: &str, method: Option<&str>, status: Option<StatusFilter>| {
        let filter = Filter {
            url: url.into(),
            method: method.map(Into::into),
            status,
        };
        let page = history.page(&filter, None, 10).unwrap();
        page.iter().map(|s| s.id.0).collect::<Vec<_>>()
    };
    assert_eq!(ids("", None, None), [4, 3, 2, 1]);
    assert_eq!(ids("uSERS", None, None), [4, 2, 1]);
    assert_eq!(ids("50%_", None, None), [1]);
    assert_eq!(ids("%", None, None), [1]);
    assert_eq!(ids("", Some("GET"), None), [4, 3, 1]);
    assert_eq!(ids("", None, Some(StatusFilter::Code(404))), [2]);
    assert_eq!(ids("", None, Some(StatusFilter::Class(4))), [3, 2]);
    assert_eq!(ids("", None, Some(StatusFilter::Failed)), [4]);
    assert_eq!(ids("users", Some("GET"), Some(StatusFilter::Class(2))), [1]);
    assert!(ids("users", Some("PUT"), None).is_empty());
}

#[test]
fn the_oldest_entries_are_pruned_on_insert() {
    let path = db("retention");
    let history = open(&path, 3);
    record_numbers(&history, 0..1000);
    let page = history.page(&Filter::default(), None, 10).unwrap();
    assert_eq!(urls(&page), ["/999", "/998", "/997"]);
    assert_eq!(history.entry(EntryId(1)).unwrap(), None);
    drop(history);

    // A lower limit applies from the next insert.
    let history = open(&path, 1);
    record(&history, "GET", "/last", 200);
    history.flush().unwrap();
    drop(history);
    let db = Connection::open(&path).unwrap();
    for table in ["entries", "exchanges"] {
        let rows: i64 = db
            .query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r.get(0))
            .unwrap();
        assert_eq!(rows, 1, "{table}");
    }
}

#[test]
fn clear_removes_the_entries_from_the_disk() {
    let path = db("clear");
    let history = open(&path, 100);
    record(&history, "GET", "http://private.test/", 200);
    history.flush().unwrap();
    assert!(contains(&bytes_on_disk(&path), "private.test"));
    history.clear().unwrap();
    assert!(!contains(&bytes_on_disk(&path), "private.test"));
    assert!(
        history
            .page(&Filter::default(), None, 10)
            .unwrap()
            .is_empty()
    );
    // Ids are not used again.
    record(&history, "GET", "/", 200);
    let page = history.page(&Filter::default(), None, 10).unwrap();
    assert_eq!(page[0].id, EntryId(2));
}

#[test]
fn a_v0_file_is_migrated() {
    let path = db("v0");
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    let v0 = Connection::open(&path).unwrap();
    v0.execute_batch("CREATE TABLE other (a); INSERT INTO other VALUES (7);")
        .unwrap();
    drop(v0);

    let history = open(&path, 10);
    record(&history, "GET", "/", 200);
    history.flush().unwrap();
    drop(history);
    let db = Connection::open(&path).unwrap();
    let read = |sql: &str| db.query_row(sql, [], |r| r.get::<_, i64>(0)).unwrap();
    assert_eq!(read("PRAGMA user_version"), 1);
    assert_eq!(read("SELECT a FROM other"), 7);
    assert_eq!(read("SELECT count(*) FROM entries"), 1);
}

#[test]
fn a_newer_or_broken_file_is_an_error_and_is_kept() {
    let path = db("newer");
    drop(open(&path, 10));
    let newer = Connection::open(&path).unwrap();
    newer.execute_batch("PRAGMA user_version = 99;").unwrap();
    drop(newer);
    let error = SqliteHistory::open(&path, 10).unwrap_err().to_string();
    assert!(error.contains("schema version 99"), "{error}");
    assert!(error.contains("history.db"), "{error}");

    let path = db("broken");
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    let text = "not a database, but long enough to have a header".repeat(20);
    fs::write(&path, &text).unwrap();
    assert!(SqliteHistory::open(&path, 10).is_err());
    assert_eq!(fs::read_to_string(&path).unwrap(), text);
}

#[test]
fn a_failed_write_is_given_by_flush_once() {
    let path = db("failed-write");
    let history = open(&path, 10);
    Connection::open(&path)
        .unwrap()
        .execute_batch("DROP TABLE exchanges;")
        .unwrap();
    record(&history, "GET", "/", 200);
    let error = history.flush().unwrap_err().to_string();
    assert!(error.contains("exchanges"), "{error}");
    assert_eq!(history.flush(), Ok(()));
}

#[test]
fn two_histories_share_a_file() {
    let path = db("shared");
    let (a, b) = (open(&path, 1000), open(&path, 1000));
    for _ in 0..50 {
        record(&a, "GET", "/a", 200);
        record(&b, "GET", "/b", 200);
    }
    a.flush().unwrap();
    b.flush().unwrap();
    assert_eq!(a.page(&Filter::default(), None, 1000).unwrap().len(), 100);
}

#[test]
fn the_default_path_is_in_the_data_folder() {
    let path = history_path().unwrap();
    assert!(path.is_absolute());
    assert!(path.ends_with("history.db"));
    assert!(path.components().any(|c| c.as_os_str() == "kerux"));
}

#[cfg(unix)]
#[test]
fn only_the_owner_can_read_it() {
    use std::os::unix::fs::PermissionsExt;
    let path = db("private");
    let history = open(&path, 10);
    record(&history, "GET", "/", 200);
    history.flush().unwrap();
    let dir = path.parent().unwrap();
    assert_eq!(fs::metadata(dir).unwrap().permissions().mode() & 0o077, 0);
    for file in fs::read_dir(dir).unwrap() {
        let file = file.unwrap();
        let mode = file.metadata().unwrap().permissions().mode();
        assert_eq!(mode & 0o077, 0, "{:?}", file.path());
    }
}

/// Every request of `examples/basic`, with its own body and with each kind
/// of body holding a secret, against a server that repeats all it gets, raw
/// and in a JSON string: no secret reaches the file.
#[test]
fn no_secret_reaches_the_file() {
    const VALUE: &str = "s3cr3t \"key\"/";
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/basic");
    let collection = FolderStorage.open(&root).unwrap();
    let keychain = OsKeychain::with_store(mock::Store::new().unwrap());
    let secrets = SecretChain::with_env(keychain, |_| Some(VALUE.into()));
    let cli = Variables::default();
    let scope = Scope::new(&collection, Some("local"), &cli).unwrap();
    let part = |content| Part {
        name: "part".into(),
        content,
        content_type: None,
        enabled: true,
    };
    let template = || "kept {{api_token}}".to_owned();
    let bodies = [
        Body::Json {
            content: template(),
        },
        Body::Form {
            fields: vec![Param::new("field", template())],
        },
        Body::Multipart {
            parts: vec![
                part(PartContent::Text(template())),
                part(PartContent::File(template())),
            ],
        },
        Body::File {
            path: template(),
            content_type: Some("{{api_token}}".into()),
        },
    ];

    let path = db("redaction");
    let history = open(&path, 1000);
    let mut credentials = Vec::new();
    let mut sent = 0;
    let mut repeated = 0;
    for (file, request) in collection.requests() {
        let (scope, _) = scope.for_request(&file).unwrap();
        let own = std::iter::once(request.body.clone());
        for body in own.chain(bodies.iter().cloned().map(Some)) {
            let request = Request {
                body,
                ..request.clone()
            };
            let prepared = prepare_request(
                &scope,
                &request,
                &secrets,
                OnUnresolved::Error,
                SendOptions::default(),
            )
            .unwrap();
            let mut echo = prepared.url.clone().into_bytes();
            for (name, value) in &prepared.headers {
                echo.extend(format!("\n{name}: {value} {value:?}").bytes());
                if let Some(basic) = value.strip_prefix("Basic ") {
                    credentials.push(basic.to_owned());
                }
            }
            for chunk in prepared.body.chunks() {
                match chunk {
                    BodyChunk::Bytes(bytes) => echo.extend_from_slice(bytes),
                    BodyChunk::File(path) => echo.extend(path.to_string_lossy().bytes()),
                }
            }
            repeated += usize::from(contains(&echo, "s3cr3t"));
            let response = Response {
                status: 200,
                headers: prepared.headers.clone(),
                body: echo,
                ..Response::default()
            };
            history.record(Entry::new(&prepared, &Ok(response), at(1)));
            sent += 1;
        }
    }
    // At least every request with one of `bodies`.
    assert!(repeated >= collection.requests().len() * bodies.len());
    history.flush().unwrap();
    let on_disk = bytes_on_disk(&path);
    assert!(!contains(&on_disk, "s3cr3t"));
    assert!(!credentials.is_empty());
    for basic in credentials {
        assert!(!contains(&on_disk, &basic));
    }
    // What is around them is kept.
    for kept in ["Bearer ***", "Basic ***", "kept ***", "field=kept%20***"] {
        assert!(contains(&on_disk, kept), "{kept}");
    }
    let page = history.page(&Filter::default(), None, 1000).unwrap();
    assert_eq!(page.len(), sent);
}
