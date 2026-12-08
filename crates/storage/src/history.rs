//! [`History`] in a SQLite database, outside the collection so it is never
//! committed to Git: [`history_path`].
//!
//! One background thread owns the only connection. Entries are queued to it
//! and written in batches, one transaction each; reads go through the same
//! queue, so they see every entry recorded before them.
//!
//! Two tables: `entries` has what a list shows and filters, small enough to
//! scan; `exchanges` has the headers and bodies, read one entry at a time.
//! Headers are text, one `Name: value` per line. The schema's version is
//! `PRAGMA user_version`, the number of [`MIGRATIONS`] applied.
//!
//! Several processes can share the file (WAL, and a wait when it is
//! locked).

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::thread::{self, JoinHandle};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use kerux_core::history::{Entry, EntryId, Filter, SentRequest, StatusFilter, Summary, cookies};
use kerux_core::{BodyChunk, History, HistoryError, RequestBody, Response, ResponseSize, Timings};
use rusqlite::{Connection, OptionalExtension, Row, TransactionBehavior, params};

/// The schema, one step per version. A released step never changes: a new
/// one is added after it.
const MIGRATIONS: &[&str] = &["
    CREATE TABLE entries (
        -- AUTOINCREMENT: the id of a removed entry is not used again.
        id INTEGER PRIMARY KEY AUTOINCREMENT,
        sent_at_us INTEGER NOT NULL, -- since 1970, UTC
        method TEXT NOT NULL,
        url TEXT NOT NULL,
        status INTEGER, -- NULL: no response
        total_us INTEGER
    ) STRICT;
    CREATE TABLE exchanges (
        id INTEGER PRIMARY KEY REFERENCES entries (id),
        request_headers TEXT NOT NULL,
        request_body BLOB, -- NULL: no body
        request_files TEXT NOT NULL, -- `<offset in request_body> <path>` lines
        request_truncated INTEGER NOT NULL,
        error TEXT, -- the rest is NULL when this is set
        reason TEXT,
        headers TEXT,
        body BLOB,
        encoding TEXT,
        truncated INTEGER,
        headers_size INTEGER,
        wire_size INTEGER,
        decoded_size INTEGER,
        first_byte_us INTEGER
    ) STRICT;
"];

/// The most entries written in one transaction.
const BATCH: usize = 256;

/// How long to wait for another process that is writing.
const BUSY_TIMEOUT: Duration = Duration::from_secs(5);

/// Where the history lives: `history.db` in the platform's local data
/// folder (`%LOCALAPPDATA%\kerux\data`, `~/Library/Application
/// Support/kerux`, `~/.local/share/kerux`). `None` when the user has no home
/// folder.
pub fn history_path() -> Option<PathBuf> {
    let dirs = directories::ProjectDirs::from("", "", "kerux")?;
    Some(dirs.data_local_dir().join("history.db"))
}

/// The history in a SQLite file. Dropping it writes what is queued.
#[derive(Debug)]
pub struct SqliteHistory {
    /// `None` only while dropping.
    jobs: Option<Sender<Job>>,
    thread: Option<JoinHandle<()>>,
}

type Task = Box<dyn FnOnce(&mut Store) + Send>;

enum Job {
    Record(Box<Entry>),
    Run(Task),
}

impl SqliteHistory {
    /// Opens the history at `path`, creating the file (readable by its owner
    /// only) and its folder, and migrating an older schema. It keeps the
    /// newest `max_entries` entries
    /// ([`DEFAULT_MAX_ENTRIES`](kerux_core::history::DEFAULT_MAX_ENTRIES)).
    /// Waits for the disk: not for the UI thread.
    pub fn open(path: &Path, max_entries: u32) -> Result<Self, HistoryError> {
        let at = |err: &dyn std::fmt::Display| HistoryError(format!("{}: {err}", path.display()));
        create_private(path).map_err(|err| at(&err))?;
        let mut connection = connect(path).map_err(|err| at(&err))?;
        migrate(&mut connection, MIGRATIONS).map_err(|err| at(&err.0))?;
        let mut store = Store {
            connection,
            max_entries,
            failed: None,
        };
        let (jobs, queue) = channel();
        let thread = thread::Builder::new()
            .name("kerux-history".into())
            .spawn(move || store.work(&queue))
            .map_err(|err| at(&err))?;
        Ok(SqliteHistory {
            jobs: Some(jobs),
            thread: Some(thread),
        })
    }

    fn send(&self, job: Job) -> Result<(), HistoryError> {
        self.jobs
            .as_ref()
            .and_then(|jobs| jobs.send(job).ok())
            .ok_or_else(stopped)
    }

    /// Runs `task` on the history thread, after everything queued, and waits
    /// for its result.
    fn run<T: Send + 'static>(
        &self,
        task: impl FnOnce(&mut Store) -> Result<T, HistoryError> + Send + 'static,
    ) -> Result<T, HistoryError> {
        let (reply, result) = channel();
        self.send(Job::Run(Box::new(move |store| {
            let _ = reply.send(task(store));
        })))?;
        result.recv().map_err(|_| stopped())?
    }
}

fn stopped() -> HistoryError {
    HistoryError("its thread stopped".into())
}

impl Drop for SqliteHistory {
    fn drop(&mut self) {
        drop(self.jobs.take());
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

impl History for SqliteHistory {
    fn record(&self, entry: Entry) {
        // A stopped thread is reported by `flush`.
        let _ = self.send(Job::Record(Box::new(entry)));
    }

    fn flush(&self) -> Result<(), HistoryError> {
        self.run(|store| store.failed.take().map_or(Ok(()), Err))
    }

    fn page(
        &self,
        filter: &Filter,
        before: Option<EntryId>,
        limit: u32,
    ) -> Result<Vec<Summary>, HistoryError> {
        let filter = filter.clone();
        self.run(move |store| page(&store.connection, &filter, before, limit).map_err(sql))
    }

    fn entry(&self, id: EntryId) -> Result<Option<Entry>, HistoryError> {
        self.run(move |store| entry(&store.connection, id).map_err(sql))
    }

    fn clear(&self) -> Result<(), HistoryError> {
        self.run(|store| {
            let connection = &mut store.connection;
            let transaction = connection
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(sql)?;
            transaction
                .execute_batch("DELETE FROM exchanges; DELETE FROM entries;")
                .map_err(sql)?;
            transaction.commit().map_err(sql)?;
            // `VACUUM` rewrites the file without the removed entries, and
            // the checkpoint empties the WAL, which still has them.
            connection
                .execute_batch("VACUUM; PRAGMA wal_checkpoint(TRUNCATE);")
                .map_err(sql)
        })
    }
}

/// What the history thread owns.
struct Store {
    connection: Connection,
    max_entries: u32,
    /// The first write that failed since the last `flush`.
    failed: Option<HistoryError>,
}

impl Store {
    fn work(&mut self, queue: &Receiver<Job>) {
        while let Ok(job) = queue.recv() {
            let mut batch = Vec::new();
            let mut next = Some(job);
            let mut task = None;
            while let Some(job) = next {
                match job {
                    Job::Record(entry) => batch.push(entry),
                    Job::Run(run) => {
                        task = Some(run);
                        break;
                    }
                }
                next = if batch.len() < BATCH {
                    queue.try_recv().ok()
                } else {
                    None
                };
            }
            if !batch.is_empty()
                && let Err(err) = self.write(&batch)
            {
                self.failed.get_or_insert(sql(err));
            }
            if let Some(task) = task {
                task(self);
            }
        }
    }

    /// Inserts `batch` and removes the oldest entries over the limit.
    fn write(&mut self, batch: &[Box<Entry>]) -> rusqlite::Result<()> {
        let transaction = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        {
            let mut entries = transaction.prepare(
                "INSERT INTO entries (sent_at_us, method, url, status, total_us)
                 VALUES (?1, ?2, ?3, ?4, ?5)",
            )?;
            let mut exchanges = transaction.prepare(
                "INSERT INTO exchanges VALUES
                 (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15)",
            )?;
            for entry in batch {
                let request = &entry.request;
                let response = entry.result.as_ref().ok();
                let id = entries.insert(params![
                    time_to_us(entry.sent_at),
                    request.method,
                    request.url,
                    response.map(|r| r.status),
                    response.map(|r| to_us(r.timings.total)),
                ])?;
                let (body, files) = body_to_columns(&request.body);
                exchanges.execute(params![
                    id,
                    headers_to_text(&request.headers),
                    body,
                    files,
                    request.truncated,
                    entry.result.as_ref().err(),
                    response.map(|r| &r.reason),
                    response.map(|r| headers_to_text(&r.headers)),
                    response.map(|r| &r.body),
                    response.and_then(|r| r.encoding.as_ref()),
                    response.map(|r| r.truncated),
                    response.map(|r| to_i64(r.size.headers)),
                    response.map(|r| to_i64(r.size.wire)),
                    response.map(|r| to_i64(r.size.decoded)),
                    response.map(|r| to_us(r.timings.first_byte)),
                ])?;
            }
        }
        let newest_removed: Option<i64> = transaction
            .query_row(
                "SELECT id FROM entries ORDER BY id DESC LIMIT 1 OFFSET ?1",
                [self.max_entries],
                |row| row.get(0),
            )
            .optional()?;
        if let Some(id) = newest_removed {
            transaction.execute("DELETE FROM exchanges WHERE id <= ?1", [id])?;
            transaction.execute("DELETE FROM entries WHERE id <= ?1", [id])?;
        }
        transaction.commit()
    }
}

fn sql(err: rusqlite::Error) -> HistoryError {
    HistoryError(err.to_string())
}

/// Creates `path`'s folder and an empty file there if there is none. On
/// Unix only the owner can read them; SQLite gives its WAL the same mode.
pub(crate) fn create_private(path: &Path) -> io::Result<()> {
    let mut dir = fs::DirBuilder::new();
    dir.recursive(true);
    let mut file = fs::OpenOptions::new();
    file.append(true).create(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
        dir.mode(0o700);
        file.mode(0o600);
    }
    if let Some(parent) = path.parent() {
        dir.create(parent)?;
    }
    file.open(path).map(drop)
}

fn connect(path: &Path) -> rusqlite::Result<Connection> {
    let connection = Connection::open(path)?;
    connection.busy_timeout(BUSY_TIMEOUT)?;
    // `PRAGMA journal_mode` answers with a row.
    connection.query_row("PRAGMA journal_mode = WAL", [], |_| Ok(()))?;
    // With WAL, a power cut can lose the last entries, never the file.
    connection.execute_batch("PRAGMA synchronous = NORMAL;")?;
    Ok(connection)
}

/// Applies the `migrations` the file does not have yet, all or none. A file
/// from a newer Kerux is an error and is not touched.
fn migrate(connection: &mut Connection, migrations: &[&str]) -> Result<(), HistoryError> {
    let version = |connection: &Connection| {
        connection
            .query_row("PRAGMA user_version", [], |row| row.get::<_, i64>(0))
            .map_err(sql)
    };
    let latest = migrations.len();
    if usize::try_from(version(connection)?) == Ok(latest) {
        return Ok(());
    }
    let transaction = connection
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(sql)?;
    // Read again: another process may have migrated it meanwhile.
    let current = version(&transaction)?;
    let pending = usize::try_from(current)
        .ok()
        .and_then(|current| migrations.get(current..))
        .ok_or_else(|| {
            HistoryError(format!(
                "schema version {current}, but this Kerux knows up to {latest}: it was written by a newer one"
            ))
        })?;
    for step in pending {
        transaction.execute_batch(step).map_err(sql)?;
    }
    transaction
        .execute_batch(&format!("PRAGMA user_version = {latest}"))
        .map_err(sql)?;
    transaction.commit().map_err(sql)
}

fn page(
    connection: &Connection,
    filter: &Filter,
    before: Option<EntryId>,
    limit: u32,
) -> rusqlite::Result<Vec<Summary>> {
    let (failed, statuses) = match filter.status {
        None => (false, None),
        Some(StatusFilter::Failed) => (true, None),
        Some(StatusFilter::Code(code)) => (false, Some((code, code))),
        Some(StatusFilter::Class(class)) => {
            let first = u16::from(class) * 100;
            (false, Some((first, first + 99)))
        }
    };
    connection
        .prepare(
            "SELECT id, sent_at_us, method, url, status, total_us FROM entries
             WHERE id < ?1
               AND (?2 = '' OR instr(lower(url), lower(?2)) > 0)
               AND (?3 IS NULL OR method = ?3)
               AND (?4 IS NULL OR status BETWEEN ?4 AND ?5)
               AND (NOT ?6 OR status IS NULL)
             ORDER BY id DESC LIMIT ?7",
        )?
        .query_map(
            params![
                before.map_or(i64::MAX, |id| id.0),
                filter.url,
                filter.method,
                statuses.map(|(first, _)| first),
                statuses.map(|(_, last)| last),
                failed,
                limit,
            ],
            |row| {
                Ok(Summary {
                    id: EntryId(row.get("id")?),
                    sent_at: time_from_us(row.get("sent_at_us")?),
                    method: row.get("method")?,
                    url: row.get("url")?,
                    status: row.get("status")?,
                    total: row.get::<_, Option<i64>>("total_us")?.map(from_us),
                })
            },
        )?
        .collect()
}

fn entry(connection: &Connection, id: EntryId) -> rusqlite::Result<Option<Entry>> {
    connection
        .query_row(
            "SELECT * FROM entries JOIN exchanges USING (id) WHERE id = ?1",
            [id.0],
            |row| {
                let sent_at = time_from_us(row.get("sent_at_us")?);
                let result = match row.get::<_, Option<String>>("error")? {
                    Some(error) => Err(error),
                    None => Ok(response(row, sent_at)?),
                };
                Ok(Entry {
                    sent_at,
                    request: SentRequest {
                        method: row.get("method")?,
                        url: row.get("url")?,
                        headers: headers_from_text(&row.get::<_, String>("request_headers")?),
                        body: body_from_columns(
                            row.get("request_body")?,
                            &row.get::<_, String>("request_files")?,
                        ),
                        truncated: row.get("request_truncated")?,
                    },
                    result,
                })
            },
        )
        .optional()
}

fn response(row: &Row<'_>, sent_at: SystemTime) -> rusqlite::Result<Response> {
    let size = |column: &str| Ok::<_, rusqlite::Error>(row.get::<_, i64>(column)?.unsigned_abs());
    let headers = headers_from_text(&row.get::<_, String>("headers")?);
    let timings = Timings {
        first_byte: from_us(row.get("first_byte_us")?),
        total: from_us(row.get("total_us")?),
    };
    Ok(Response {
        status: row.get("status")?,
        reason: row.get("reason")?,
        cookies: cookies(&headers, sent_at + timings.first_byte),
        headers,
        body: row.get("body")?,
        encoding: row.get("encoding")?,
        truncated: row.get("truncated")?,
        size: ResponseSize {
            headers: size("headers_size")?,
            wire: size("wire_size")?,
            decoded: size("decoded_size")?,
        },
        timings,
    })
}

/// `text` on one line. Only a header or a path that could not be sent has a
/// line break.
fn one_line(text: &str) -> String {
    text.replace(['\r', '\n'], " ")
}

fn headers_to_text(headers: &[(String, String)]) -> String {
    headers
        .iter()
        .map(|(name, value)| format!("{}: {}\n", one_line(name), one_line(value)))
        .collect()
}

fn headers_from_text(text: &str) -> Vec<(String, String)> {
    text.split_terminator('\n')
        .map(|line| {
            let (name, value) = line.split_once(": ").unwrap_or((line, ""));
            (name.to_owned(), value.to_owned())
        })
        .collect()
}

/// The body's bytes, joined, and where its files go between them.
fn body_to_columns(body: &RequestBody) -> (Option<Vec<u8>>, String) {
    if body.is_none() {
        return (None, String::new());
    }
    let mut bytes = Vec::new();
    let mut files = String::new();
    for chunk in body.chunks() {
        match chunk {
            BodyChunk::Bytes(more) => bytes.extend_from_slice(more),
            BodyChunk::File(path) => {
                let path = one_line(&path.to_string_lossy());
                files.push_str(&format!("{} {path}\n", bytes.len()));
            }
        }
    }
    (Some(bytes), files)
}

fn body_from_columns(bytes: Option<Vec<u8>>, files: &str) -> RequestBody {
    let Some(bytes) = bytes else {
        return RequestBody::default();
    };
    if files.is_empty() {
        return RequestBody::bytes(bytes);
    }
    let mut body = RequestBody::default();
    let mut done = 0;
    for line in files.split_terminator('\n') {
        let (offset, path) = line.split_once(' ').unwrap_or(("", line));
        let offset = offset.parse().unwrap_or(done).clamp(done, bytes.len());
        if offset > done {
            body.push_bytes(&bytes[done..offset]);
        }
        done = offset;
        body.push(BodyChunk::File(path.into()));
    }
    if done < bytes.len() {
        body.push_bytes(&bytes[done..]);
    }
    body
}

fn to_i64(n: u64) -> i64 {
    i64::try_from(n).unwrap_or(i64::MAX)
}

fn to_us(duration: Duration) -> i64 {
    i64::try_from(duration.as_micros()).unwrap_or(i64::MAX)
}

fn from_us(us: i64) -> Duration {
    Duration::from_micros(us.unsigned_abs())
}

/// A time before 1970 (a clock that is off) is 1970.
fn time_to_us(time: SystemTime) -> i64 {
    to_us(time.duration_since(UNIX_EPOCH).unwrap_or_default())
}

fn time_from_us(us: i64) -> SystemTime {
    UNIX_EPOCH + from_us(us)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn user_version(connection: &Connection) -> i64 {
        connection
            .query_row("PRAGMA user_version", [], |row| row.get(0))
            .unwrap()
    }

    #[test]
    fn migrations_run_once_in_order_and_keep_the_rows() {
        let mut db = Connection::open_in_memory().unwrap();
        let v1 = "CREATE TABLE t (a INTEGER); INSERT INTO t VALUES (7);";
        let v2 = "ALTER TABLE t ADD COLUMN b INTEGER NOT NULL DEFAULT 1;";
        migrate(&mut db, &[v1]).unwrap();
        assert_eq!(user_version(&db), 1);
        for _ in 0..2 {
            migrate(&mut db, &[v1, v2]).unwrap();
            assert_eq!(user_version(&db), 2);
        }
        let rows: (i64, i64, i64) = db
            .query_row("SELECT count(*), a, b FROM t", [], |row| {
                Ok((row.get(0)?, row.get(1)?, row.get(2)?))
            })
            .unwrap();
        assert_eq!(rows, (1, 7, 1));
    }

    #[test]
    fn a_failed_migration_changes_nothing() {
        let mut db = Connection::open_in_memory().unwrap();
        let steps = ["CREATE TABLE t (a INTEGER);", "not SQL"];
        assert!(migrate(&mut db, &steps).is_err());
        assert_eq!(user_version(&db), 0);
        assert!(db.prepare("SELECT * FROM t").is_err());
    }

    #[test]
    fn request_bodies_round_trip() {
        let bytes = |text: &str| BodyChunk::Bytes(text.into());
        let file = |path: &str| BodyChunk::File(path.into());
        for chunks in [
            vec![],
            vec![bytes("")],
            vec![bytes("{}")],
            vec![file("a b.bin")],
            vec![bytes("--x"), file("a"), bytes("--y"), file("b"), file("c")],
            vec![file("a"), bytes("--x--")],
        ] {
            let body = RequestBody::from_chunks(chunks);
            let (stored, files) = body_to_columns(&body);
            assert_eq!(body_from_columns(stored, &files), body);
        }
    }

    #[test]
    fn headers_round_trip() {
        let headers: Vec<(String, String)> = [("A", "b: c"), ("A", ""), ("X-Y", " z ")]
            .map(|(n, v)| (n.to_owned(), v.to_owned()))
            .into();
        assert_eq!(headers_from_text(&headers_to_text(&headers)), headers);
        assert!(headers_from_text("").is_empty());
        assert_eq!(
            headers_to_text(&[("A".into(), "b\r\nC: d".into())]),
            "A: b  C: d\n"
        );
    }
}
