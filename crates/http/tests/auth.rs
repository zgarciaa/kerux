//! Basic, Bearer and API key auth (Phase 1, milestone 9): each type reaches
//! `bench-server` with its variables and secrets resolved, inherited from
//! the nearest folder that sets one or from the collection.

#[path = "common/auth.rs"]
mod common;

use std::net::SocketAddr;
use std::time::SystemTime;

use common::{BASIC, KEY, LITERAL, PATHS, TOKEN, block_on, collection, prepared, request_mut};
use kerux_core::history::Entry;
use kerux_core::model::{Collection, Param};
use kerux_core::{HttpClient, PreparedRequest};
use kerux_http::{Flavor, HttpEngine};
use serde_json::Value;
use xtask::server;

/// `/echo`'s document for `request`.
fn echo(engine: &HttpEngine, request: PreparedRequest) -> Value {
    let response = block_on(engine.send(request)).unwrap();
    assert_eq!(response.status, 200);
    serde_json::from_slice(&response.body).unwrap()
}

/// The values of the echoed header `name` (lowercase).
fn received<'e>(echo: &'e Value, name: &str) -> Vec<&'e str> {
    echo["headers"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|pair| pair[0] == name)
        .map(|pair| pair[1].as_str().unwrap())
        .collect()
}

#[test]
fn each_auth_type_reaches_the_server() {
    let addr = server::spawn(0).unwrap();
    let engine = HttpEngine::start(Flavor::default()).unwrap();
    let collection = collection(addr);
    let echo = |path: &str| echo(&engine, prepared(&collection, path));
    let bearer = format!("Bearer {TOKEN}");
    let basic = format!("Basic {BASIC}");
    let literal = format!("Bearer {LITERAL}");
    // Path, `Authorization`, `X-Api-Key`, URI.
    let cases: [(&str, &[&str], &[&str], String); 6] = [
        ("me.toml", &[&bearer], &[], "/echo".into()),
        ("public.toml", &[], &[], "/echo".into()),
        ("admin/purge.toml", &[&basic], &[], "/echo".into()),
        ("admin/keys/list.toml", &[], &[KEY], "/echo".into()),
        (
            "admin/keys/query.toml",
            &[],
            &[],
            format!("/echo?api_key={KEY}"),
        ),
        ("admin/keys/literal.toml", &[&literal], &[], "/echo".into()),
    ];
    for (path, authorization, key, uri) in cases {
        let echo = echo(path);
        assert_eq!(received(&echo, "authorization"), authorization, "{path}");
        assert_eq!(received(&echo, "x-api-key"), key, "{path}");
        assert_eq!(echo["uri"], uri, "{path}");
    }
}

/// `/echo` sends back the headers and the URI it got: the history entry
/// (Phase 1, milestone 12) keeps that response without the credentials.
#[test]
fn a_history_entry_hides_the_credentials_the_server_repeats() {
    let addr = server::spawn(0).unwrap();
    let engine = HttpEngine::start(Flavor::default()).unwrap();
    let collection = collection(addr);
    for path in PATHS {
        let request = prepared(&collection, path);
        let result = block_on(engine.send(request.clone()));
        let entry = Entry::new(&request, &result, SystemTime::now());
        let shown = format!("{:?}", entry.request);
        let body = String::from_utf8(entry.result.unwrap().body).unwrap();
        for credential in [TOKEN, KEY, LITERAL, BASIC] {
            assert!(!shown.contains(credential), "{shown}");
            assert!(!body.contains(credential), "{body}");
        }
        let public = path == "public.toml";
        assert_eq!(body.contains("***"), !public, "{body}");
        assert_eq!(shown.contains("***"), !public, "{shown}");
    }
}

#[test]
fn a_header_set_by_hand_is_sent_instead() {
    let addr = server::spawn(0).unwrap();
    let engine = HttpEngine::start(Flavor::default()).unwrap();
    let mut collection = collection(addr);
    request_mut(&mut collection, "me.toml").headers =
        vec![Param::new("authorization", "Digest mine")];
    request_mut(&mut collection, "admin/keys/list.toml").headers =
        vec![Param::new("X-API-KEY", "mine")];
    let me = echo(&engine, prepared(&collection, "me.toml"));
    assert_eq!(received(&me, "authorization"), ["Digest mine"]);
    let list = echo(&engine, prepared(&collection, "admin/keys/list.toml"));
    assert_eq!(received(&list, "x-api-key"), ["mine"]);
}

/// `path` with its URL pointing at `/redirect-to` the server at `target`.
fn redirected(collection: &mut Collection, path: &str, target: SocketAddr) -> PreparedRequest {
    let request = request_mut(collection, path);
    request.url = "{{base_url}}/redirect-to".into();
    request.query = vec![Param::new("url", format!("http://{target}/echo"))];
    prepared(collection, path)
}

#[test]
fn an_api_key_header_is_not_sent_to_another_origin() {
    let addr = server::spawn(0).unwrap();
    let other = server::spawn(0).unwrap();
    let engine = HttpEngine::start(Flavor::default()).unwrap();
    let mut collection = collection(addr);
    let path = "admin/keys/list.toml";

    let same = echo(&engine, redirected(&mut collection, path, addr));
    assert_eq!(received(&same, "x-api-key"), [KEY]);
    let cross = echo(&engine, redirected(&mut collection, path, other));
    assert!(received(&cross, "x-api-key").is_empty(), "{cross}");
    // Nor Basic's `Authorization` (milestone 7).
    let cross = echo(
        &engine,
        redirected(&mut collection, "admin/purge.toml", other),
    );
    assert!(received(&cross, "authorization").is_empty(), "{cross}");
}
