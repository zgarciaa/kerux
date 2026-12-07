//! Asserts (Phase 1, milestone 13) over the wire: every request of
//! `examples/basic` is sent to `bench-server` and passes its asserts.

#[path = "common/auth.rs"]
mod common;

use std::path::Path;

use common::block_on;
use kerux_core::model::{SecretRef, Sensitive, Variables};
use kerux_core::vars::{OnUnresolved, Scope, SecretError, SecretKey, SecretStore};
use kerux_core::{HttpClient, SendOptions, Storage, asserts, prepare_request};
use kerux_http::{Flavor, HttpEngine};
use kerux_storage::FolderStorage;
use xtask::server;

/// A value for every secret.
struct AnySecret;

impl SecretStore for AnySecret {
    fn get(&self, key: &SecretKey<'_>, _: &SecretRef) -> Result<Sensitive, SecretError> {
        Ok(Sensitive::new(format!("s3cr3t-{}", key.name)))
    }
}

#[test]
fn examples_basic_passes_its_asserts() {
    let addr = server::spawn(0).unwrap();
    let engine = HttpEngine::start(Flavor::default()).unwrap();
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/basic");
    let collection = FolderStorage.open(&root).unwrap();
    let base_url = format!("http://{addr}");
    let cli: Variables = [("base_url", base_url.as_str())].into_iter().collect();
    let run = Scope::new(&collection, Some("ci"), &cli).unwrap();

    let mut checked = 0;
    for (path, _) in collection.requests() {
        let (scope, request) = run.for_request(&path).unwrap();
        let prepared = prepare_request(
            &scope,
            request,
            &AnySecret,
            OnUnresolved::Error,
            SendOptions::default(),
        )
        .unwrap();
        let response = block_on(engine.send(prepared.clone())).unwrap();
        let results = asserts::check(&prepared, &response);
        assert_eq!(results.len(), request.asserts.len(), "{path}");
        for result in &results {
            assert!(result.passed(), "{path}: {result:?}");
        }
        checked += results.len();
    }
    assert!(checked > 20, "{checked}");
}
