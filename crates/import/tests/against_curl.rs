//! Imported commands against curl itself: both send the same command to
//! `bench-server`, whose `/echo` returns what it received.

use std::collections::BTreeMap;
use std::future::Future;
use std::io::ErrorKind;
use std::path::Path;
use std::pin::pin;
use std::process::Command;
use std::sync::Arc;
use std::task::{Context, Poll, Wake, Waker};
use std::thread::{self, Thread};

use kerux_core::model::{
    Auth, Collection, CollectionFile, CollectionId, Item, RequestEntry, Revision, SPEC_VERSION,
    VariableDecls, Variables,
};
use kerux_core::vars::{NoSecrets, OnUnresolved, Scope};
use kerux_core::{HttpClient, SendOptions, prepare_request};
use kerux_http::{Flavor, HttpEngine};
use kerux_import::curl;
use serde_json::Value;

struct Unpark(Thread);

impl Wake for Unpark {
    fn wake(self: Arc<Self>) {
        self.0.unpark();
    }
}

fn block_on<F: Future>(future: F) -> F::Output {
    let mut future = pin!(future);
    let waker = Waker::from(Arc::new(Unpark(thread::current())));
    let mut cx = Context::from_waker(&waker);
    loop {
        if let Poll::Ready(out) = future.as_mut().poll(&mut cx) {
            return out;
        }
        thread::park();
    }
}

/// What `/echo` received, in a form that is the same for both: without the
/// headers each client adds on its own, the multipart boundary, and the
/// ways to encode the same query or form.
fn received(echo: &[u8]) -> (String, String, BTreeMap<String, String>, String) {
    let echo: Value = serde_json::from_slice(echo).unwrap();
    let text = |value: &Value| value.as_str().unwrap().to_owned();
    let mut headers: BTreeMap<String, String> = echo["headers"]
        .as_array()
        .unwrap()
        .iter()
        .map(|header| (text(&header[0]), text(&header[1])))
        .filter(|(name, value)| {
            !matches!(&**name, "host" | "accept-encoding" | "content-length")
                && (&**name, &**value) != ("accept", "*/*")
                && !(name == "user-agent" && value.starts_with("curl/"))
        })
        .collect();
    let mut body = text(&echo["body"]);
    if let Some(content_type) = headers.get_mut("content-type") {
        if let Some((kind, boundary)) = content_type.clone().split_once("; boundary=") {
            body = body.replace(boundary, "BOUNDARY");
            *content_type = kind.to_owned();
        } else if content_type.starts_with("application/x-www-form-urlencoded") {
            body = body.replace('+', "%20");
        }
    }
    let uri = text(&echo["uri"])
        .replace('+', "%20")
        .replace('[', "%5B")
        .replace(']', "%5D");
    (text(&echo["method"]), uri, headers, body)
}

/// The collection a pasted command would be in, with an auth that must not
/// reach it.
fn collection(request: kerux_core::model::Request) -> Collection {
    let id = "0b6f6a3e-5d2c-4f1e-9a7b-3c8d2e1f4a50".to_owned();
    Collection {
        root: Path::new(env!("CARGO_MANIFEST_DIR")).to_owned(),
        file: CollectionFile {
            version: SPEC_VERSION,
            id: CollectionId::try_from(id).unwrap(),
            name: "Test".into(),
            description: None,
            order: Vec::new(),
            variables: VariableDecls::default(),
            auth: Auth::Basic {
                username: "collection".into(),
                password: Default::default(),
            },
        },
        revision: Revision::of(b""),
        items: vec![Item::Request(RequestEntry {
            file_name: "r.toml".into(),
            request,
            revision: Revision::of(b""),
        })],
        environments: BTreeMap::new(),
        broken_environments: BTreeMap::new(),
        warnings: Vec::new(),
    }
}

#[test]
fn imported_commands_send_what_curl_sends() {
    let url = format!("http://{}/echo", xtask::server::spawn(0).unwrap());
    let engine = HttpEngine::start(Flavor::default()).unwrap();
    // Arguments without shell quotes: `|` separates them, `URL` is /echo.
    for arguments in [
        "URL?a=1&b=x%20y&c=x+y#top",
        r"URL?a\[0\]=1",
        "-X|DELETE|URL|-H|X-A:  1 |-H|X-B;|-H|X-C:",
        "URL|-d|a=1|-d|b=x%26y|-d|c=",
        "URL|-d|{\"a\": \"b=c\"}",
        "URL|-d|",
        "URL|-H|Content-Type: application/json|--data-raw|{\"a\": \"é\"}\n",
        "URL|-H|Content-Type: text/plain|--data-binary|@Cargo.toml",
        "URL|--data-urlencode|a=x &=+é|--data-urlencode|=b c",
        "URL|--data-urlencode|a=x &=+é|--data-urlencode|b=c d",
        "-G|URL?z=1|-d|a=1|--data-urlencode|b=x &",
        "URL|-u|ada:pa:ss",
        "URL|-u|ada:1|-H|Authorization: Bearer abc",
        "URL|-u|ada:1|-H|Authorization: custom",
        "URL|-b|a=1|-b|b=2; c=3|-A|agent|-e|http://r/",
        "URL|-b|a=1|-H|Cookie: z=9",
        "URL|-F|a= x |-F|b=\"x;y\\\"z\";type=text/plain; charset=utf-8|-F|f=@Cargo.toml",
        "URL|-F|f=@src/lib.rs;type=text/x-rust|--form-string|s=@x;y",
    ] {
        let arguments: Vec<String> = arguments
            .split('|')
            .map(|argument| argument.replace("URL", &url))
            .collect();
        let output = Command::new("curl")
            .args(["-q", "--silent", "--show-error", "--noproxy", "*"])
            .args(&arguments)
            .current_dir(env!("CARGO_MANIFEST_DIR"))
            .output();
        let output = match output {
            Err(e) if e.kind() == ErrorKind::NotFound && std::env::var_os("CI").is_none() => {
                eprintln!("skipped: curl is not installed");
                return;
            }
            output => output.unwrap(),
        };
        assert!(output.status.success(), "{arguments:?}: {output:?}");

        let mut command = "curl".to_owned();
        for argument in &arguments {
            command.push_str(&format!(" '{}'", argument.replace('\'', r"'\''")));
        }
        let collection = collection(curl::parse(&command).unwrap().request);
        let cli = Variables::default();
        let run = Scope::new(&collection, None, &cli).unwrap();
        let (scope, request) = run.for_request("r.toml").unwrap();
        let prepared = prepare_request(
            &scope,
            request,
            &NoSecrets,
            OnUnresolved::Error,
            SendOptions::default(),
        )
        .unwrap();
        let response = block_on(engine.send(prepared)).unwrap();
        assert_eq!(
            received(&response.body),
            received(&output.stdout),
            "{command}"
        );
    }
}
