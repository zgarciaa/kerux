//! The run loop: [`Run`] sends the requests of a collection, or of one of
//! its folders, in display order and checks their asserts. It emits an
//! [`Event`] per step; the CLI's reporters and the GUI's "run folder" only
//! show them.
//!
//! What a [`Report`] holds is safe to print: the request's secrets are
//! `***`, as in the [history](crate::history).

use std::collections::{HashMap, HashSet};
use std::error::Error;
use std::fmt;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use crate::asserts::{self, TestResult};
use crate::http::{HttpClient, HttpError, PreparedRequest, Response, SendOptions};
use crate::model::{
    COLLECTION_FILE, Collection, FOLDER_FILE, FileError, Item, Request, SecretRef, Sensitive,
    Variables,
};
use crate::prepare::prepare_request;
use crate::redact::Secrets;
use crate::vars::{OnUnresolved, Scope, SecretError, SecretKey, SecretStore, UnknownEnvironment};

/// What to run, and how.
#[derive(Clone, Debug, Default)]
pub struct RunOptions {
    /// The active environment, by file stem.
    pub environment: Option<String>,
    /// Only the requests under this folder: its path inside the collection,
    /// `users` or `users/admin/`.
    pub folder: Option<String>,
    /// Stop after the first request that fails.
    pub bail: bool,
    pub on_unresolved: OnUnresolved,
    /// Every request is sent with these: one cookie jar for the whole run.
    pub send: SendOptions,
}

/// Why a run cannot start. Nothing was sent.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RunError {
    UnknownEnvironment(UnknownEnvironment),
    UnknownFolder(String),
    /// Files the run needs that do not load: requests or folders it would
    /// run, or its environment. Never empty.
    Broken(Vec<FileError>),
}

impl fmt::Display for RunError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            RunError::UnknownEnvironment(error) => error.fmt(f),
            RunError::UnknownFolder(path) => write!(f, "the collection has no folder `{path}`"),
            RunError::Broken(errors) => {
                for (i, error) in errors.iter().enumerate() {
                    if i > 0 {
                        f.write_str("\n")?;
                    }
                    error.fmt(f)?;
                }
                Ok(())
            }
        }
    }
}

impl Error for RunError {}

/// A step of a run. Each request gives `Started`, then `Received` if it was
/// sent, then `Finished`.
#[derive(Debug)]
pub enum Event<'e> {
    Started {
        /// The request's path inside the collection.
        path: &'e str,
        request: &'e Request,
    },
    /// The response, or why there is none, before its asserts are checked.
    /// Neither is redacted.
    Received {
        path: &'e str,
        request: &'e PreparedRequest,
        result: &'e Result<Response, HttpError>,
    },
    Finished(&'e Report),
}

/// What came of one request.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Report {
    /// Inside the collection: `users/create-user.toml`.
    pub path: String,
    /// The display name.
    pub name: String,
    pub method: String,
    /// As sent, each secret as `***`; as written in the file when its
    /// variables did not resolve.
    pub url: String,
    pub outcome: Outcome,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// A response came, whatever its status: only asserts judge it.
    Response {
        status: u16,
        /// Empty for a code that has none.
        reason: String,
        /// Until the last byte of the body.
        total: Duration,
        /// One per assert, in file order.
        tests: Vec<TestResult>,
    },
    /// No response: the request could not be prepared, or sending it
    /// failed.
    Error(String),
}

impl Report {
    /// A response came and every assert passed.
    pub fn passed(&self) -> bool {
        match &self.outcome {
            Outcome::Response { tests, .. } => tests.iter().all(TestResult::passed),
            Outcome::Error(_) => false,
        }
    }
}

/// The totals of a run.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Summary {
    pub passed: usize,
    /// With a failed assert, or without a response.
    pub failed: usize,
    /// Left out by [`RunOptions::bail`].
    pub not_run: usize,
    pub asserts_passed: usize,
    pub asserts_failed: usize,
    pub elapsed: Duration,
}

impl Summary {
    /// No request failed.
    pub fn success(&self) -> bool {
        self.failed == 0
    }

    fn add(&mut self, report: &Report) {
        if report.passed() {
            self.passed += 1;
        } else {
            self.failed += 1;
        }
        if let Outcome::Response { tests, .. } = &report.outcome {
            let passed = tests.iter().filter(|test| test.passed()).count();
            self.asserts_passed += passed;
            self.asserts_failed += tests.len() - passed;
        }
    }
}

/// A run that can start: its environment and folder exist and every file it
/// needs loaded.
#[derive(Clone, Debug)]
pub struct Run<'a> {
    collection: &'a Collection,
    scope: Scope<'a>,
    /// Path and request, in the order they are sent.
    requests: Vec<(String, &'a Request)>,
    options: RunOptions,
}

impl<'a> Run<'a> {
    /// Checks `options` against `collection`. `variables` are the `--var`
    /// values (empty for the GUI).
    ///
    /// Only the files the run needs have to load; what else is broken is in
    /// [`Collection::errors`].
    pub fn new(
        collection: &'a Collection,
        variables: &'a Variables,
        options: RunOptions,
    ) -> Result<Self, RunError> {
        let mut broken = Vec::new();
        let environment = options.environment.as_deref();
        let broken_environment =
            environment.and_then(|name| collection.broken_environments.get(name));
        let scope = match broken_environment {
            Some(error) => {
                broken.push(error.clone());
                None
            }
            None => Some(
                Scope::new(collection, environment, variables)
                    .map_err(RunError::UnknownEnvironment)?,
            ),
        };
        let (items, prefix) = match &options.folder {
            None => (&collection.items[..], String::new()),
            Some(path) => subtree(collection, path)?,
        };
        let mut requests = Vec::new();
        collect(items, &prefix, &mut requests, &mut broken);
        match scope {
            Some(scope) if broken.is_empty() => Ok(Run {
                collection,
                scope,
                requests,
                options,
            }),
            _ => Err(RunError::Broken(broken)),
        }
    }

    /// How many requests it sends.
    pub fn len(&self) -> usize {
        self.requests.len()
    }

    pub fn is_empty(&self) -> bool {
        self.requests.is_empty()
    }

    /// The path and the request of each one, in the order they are sent.
    pub fn requests(&self) -> impl Iterator<Item = (&str, &'a Request)> {
        self.requests
            .iter()
            .map(|(path, request)| (path.as_str(), *request))
    }

    /// The files whose `[scripts]` belong to this run, which does not run
    /// them (Phase 3): the collection's, its folders' and its requests'.
    pub fn ignored_scripts(&self) -> Vec<String> {
        let mut files = Vec::new();
        if !self.is_empty() && !self.collection.file.scripts.is_empty() {
            files.push(COLLECTION_FILE.to_owned());
        }
        let mut seen = HashSet::new();
        for (path, request) in &self.requests {
            let (folders, _) = self
                .collection
                .request_with_folders(path)
                .expect("the path comes from the same collection");
            let mut dir = String::new();
            for folder in folders {
                dir.push_str(&folder.dir_name);
                dir.push('/');
                if !folder.file.scripts.is_empty() && seen.insert(dir.clone()) {
                    files.push(format!("{dir}{FOLDER_FILE}"));
                }
            }
            if !request.scripts.is_empty() {
                files.push(path.clone());
            }
        }
        files
    }

    /// Sends the requests one after another. Each secret is read once for
    /// the whole run.
    ///
    /// Dropping the future cancels the request in flight and ends the run.
    /// It reads secrets and checks asserts between requests: not for the UI
    /// thread.
    pub async fn execute<S: SecretStore>(
        &self,
        client: &dyn HttpClient,
        secrets: &S,
        mut on_event: impl FnMut(Event<'_>),
    ) -> Summary {
        let started = Instant::now();
        let secrets = ReadOnce {
            store: secrets,
            values: Mutex::default(),
        };
        let mut summary = Summary::default();
        for (i, (path, request)) in self.requests.iter().enumerate() {
            on_event(Event::Started { path, request });
            let report = self
                .send(path, request, client, &secrets, &mut on_event)
                .await;
            summary.add(&report);
            on_event(Event::Finished(&report));
            if self.options.bail && !report.passed() {
                summary.not_run = self.requests.len() - i - 1;
                break;
            }
        }
        summary.elapsed = started.elapsed();
        summary
    }

    async fn send<S: SecretStore>(
        &self,
        path: &str,
        request: &Request,
        client: &dyn HttpClient,
        secrets: &ReadOnce<'_, S>,
        on_event: &mut impl FnMut(Event<'_>),
    ) -> Report {
        let report = |url: String, outcome: Outcome| Report {
            path: path.to_owned(),
            name: request.name.clone(),
            method: request.method.as_str().to_owned(),
            url,
            outcome,
        };
        let (scope, _) = self
            .scope
            .for_request(path)
            .expect("the path comes from the same collection");
        let prepared = match prepare_request(
            &scope,
            request,
            secrets,
            self.options.on_unresolved,
            self.options.send.clone(),
        ) {
            Ok(prepared) => prepared,
            Err(error) => return report(request.url.clone(), Outcome::Error(error.to_string())),
        };
        let result = client.send(prepared.clone()).await;
        on_event(Event::Received {
            path,
            request: &prepared,
            result: &result,
        });
        let hidden = Secrets::of(&prepared);
        let outcome = match result {
            Ok(response) => Outcome::Response {
                tests: asserts::check(&prepared, &response),
                status: response.status,
                reason: response.reason,
                total: response.timings.total,
            },
            Err(error) => Outcome::Error(hidden.hide(&error.kind.to_string())),
        };
        report(hidden.hide(prepared.shown_url()), outcome)
    }
}

/// The entries of the folder at `path` and their path prefix, `users/`. A
/// folder that did not load, or that is inside one, is
/// [`RunError::Broken`].
fn subtree<'a>(collection: &'a Collection, path: &str) -> Result<(&'a [Item], String), RunError> {
    let unknown = || RunError::UnknownFolder(path.to_owned());
    let mut items = &collection.items[..];
    let mut prefix = String::new();
    for part in path.strip_suffix('/').unwrap_or(path).split('/') {
        let folder = items
            .iter()
            .find(|item| item.order_name().strip_suffix('/') == Some(part))
            .ok_or_else(unknown)?;
        match folder {
            Item::Folder(folder) => items = &folder.items,
            Item::Broken(entry) => return Err(RunError::Broken(vec![entry.error.clone()])),
            Item::Request(_) => return Err(unknown()),
        }
        prefix.push_str(part);
        prefix.push('/');
    }
    Ok((items, prefix))
}

/// The requests under `items`, depth first in display order, and the
/// errors of what did not load.
fn collect<'a>(
    items: &'a [Item],
    prefix: &str,
    requests: &mut Vec<(String, &'a Request)>,
    broken: &mut Vec<FileError>,
) {
    for item in items {
        match item {
            Item::Request(entry) => {
                requests.push((format!("{prefix}{}", entry.file_name), &entry.request));
            }
            Item::Folder(folder) => {
                let prefix = format!("{prefix}{}/", folder.dir_name);
                collect(&folder.items, &prefix, requests, broken);
            }
            Item::Broken(entry) => broken.push(entry.error.clone()),
        }
    }
}

/// Environment and name: a run has one collection.
type SecretId = (Option<String>, String);

/// Asks `store` for each secret once, errors included: a keychain can take
/// milliseconds per read, or ask the user each time.
struct ReadOnce<'s, S> {
    store: &'s S,
    values: Mutex<HashMap<SecretId, Result<Sensitive, SecretError>>>,
}

impl<S: SecretStore> SecretStore for ReadOnce<'_, S> {
    fn get(&self, key: &SecretKey<'_>, reference: &SecretRef) -> Result<Sensitive, SecretError> {
        let id = (key.environment.map(str::to_owned), key.name.to_owned());
        self.values
            .lock()
            .unwrap()
            .entry(id)
            .or_insert_with(|| self.store.get(key, reference))
            .clone()
    }
}

#[cfg(test)]
mod tests;
