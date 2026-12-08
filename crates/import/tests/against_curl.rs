//! Imported and exported commands against curl itself: curl and Kerux send
//! the same request to `bench-server`, whose `/echo` returns what it received.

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
use kerux_core::vars::{NoSecrets, OnUnresolved, Scope, SecretStore};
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
    // Apple's curl joins several `-b` with `;`, others with `; ` (RFC 6265).
    if let Some(cookie) = headers.get_mut("cookie") {
        let pairs: Vec<&str> = cookie.split(';').map(str::trim).collect();
        *cookie = pairs.join("; ");
    }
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
            scripts: Default::default(),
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

/// What `/echo` answers when Kerux sends the request at `path`.
fn send(
    engine: &HttpEngine,
    collection: &Collection,
    path: &str,
    secrets: &dyn SecretStore,
) -> Vec<u8> {
    let cli = Variables::default();
    let run = Scope::new(collection, None, &cli).unwrap();
    let (scope, request) = run.for_request(path).unwrap();
    let options = SendOptions::default();
    let prepared = prepare_request(&scope, request, secrets, OnUnresolved::Error, options).unwrap();
    block_on(engine.send(prepared)).unwrap().body.to_vec()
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
        let sent = send(&engine, &collection, "r.toml", &NoSecrets);
        assert_eq!(received(&sent), received(&output.stdout), "{command}");
    }
}

/// Exported commands, run by bash. Not on Windows, where Git's bash changes
/// arguments that look like paths.
#[cfg(unix)]
#[test]
fn exported_commands_send_what_kerux_sends() {
    use kerux_core::model::{
        ApiKeyLocation, Body, Method, Param, Part, PartContent, Request, Scripts, Sensitive,
    };
    use kerux_import::curl::{Names, Secrets, export};

    if Command::new("curl").arg("--version").output().is_err() && std::env::var_os("CI").is_none() {
        eprintln!("skipped: curl is not installed");
        return;
    }
    let url = format!("http://{}/echo", xtask::server::spawn(0).unwrap());
    let engine = HttpEngine::start(Flavor::default()).unwrap();
    let plain = Request {
        name: "r".into(),
        description: None,
        method: Method::try_from("POST".to_owned()).unwrap(),
        url: url.clone(),
        query: Vec::new(),
        headers: Vec::new(),
        variables: Variables::default(),
        auth: Auth::Inherit,
        body: None,
        scripts: Scripts::default(),
        asserts: Vec::new(),
    };
    let odd = "it's \\n \\{{x}} \"$HOME\" `id` !x\r\n\té 😀 %41 a=b&c;d,e+f \u{1b}";
    let part = |name: &str, content: PartContent, content_type: Option<&str>| Part {
        name: name.into(),
        content,
        content_type: content_type.map(str::to_owned),
        enabled: true,
    };
    let text = |text: &str| PartContent::Text(text.into());
    let file = |path: &str| PartContent::File(path.into());
    let method = |method: &str| Method::try_from(method.to_owned()).unwrap();
    let with_body = |body| Request {
        body: Some(body),
        ..plain.clone()
    };
    let parts = vec![
        part("a", text("@Cargo.toml"), None),
        part("b", text(odd), None),
        part("c", text(odd), Some("text/plain; charset=utf-8")),
        part("d", text("<Cargo.toml"), Some("text/plain")),
        part("e \"é", text(""), None),
        part("f", file("Cargo.toml"), None),
        part("g", file("tests/fixtures/curl/chrome-get-cmd.txt"), None),
        part("h", file("src/lib.rs"), Some("text/x-rust")),
    ];
    let requests = [
        plain.clone(),
        Request {
            method: method("GET"),
            url: format!("{url}?a=[1]&b={{x,y}}&c='é' \"<>`^|"),
            query: vec![Param::new(odd, odd), Param::new("flag", "")],
            headers: vec![
                Param::new("X-A", " it's \t\"é\" !"),
                Param::new("X-Empty", ""),
                Param::new("authorization", "custom"),
            ],
            ..plain.clone()
        },
        Request {
            method: method("M'$x"),
            auth: Auth::Bearer {
                token: Sensitive::new("a b'c"),
            },
            ..with_body(Body::Json {
                content: odd.into(),
            })
        },
        Request {
            method: method("GET"),
            auth: Auth::None,
            ..with_body(Body::Text {
                content: "@Cargo.toml".into(),
                content_type: None,
            })
        },
        Request {
            auth: Auth::Basic {
                username: "a:b".into(),
                password: Sensitive::new("é'\""),
            },
            ..with_body(Body::Xml {
                content: String::new(),
            })
        },
        Request {
            auth: Auth::ApiKey {
                name: "k y".into(),
                value: Sensitive::new("a&b"),
                location: ApiKeyLocation::Query,
            },
            ..with_body(Body::Form {
                fields: vec![Param::new(odd, odd), Param::new("b", "")],
            })
        },
        with_body(Body::Form { fields: Vec::new() }),
        with_body(Body::File {
            path: "Cargo.toml".into(),
            content_type: None,
        }),
        with_body(Body::Multipart {
            parts: parts.clone(),
        }),
        Request {
            headers: vec![Param::new("Content-Type", "multipart/form-data")],
            ..with_body(Body::Multipart { parts })
        },
    ];
    for request in requests {
        let collection = collection(request);
        let cli = Variables::default();
        let run = Scope::new(&collection, None, &cli).unwrap();
        let (scope, request) = run.for_request("r.toml").unwrap();
        let secrets = Secrets::Include(&NoSecrets);
        let command = export(&scope, request, Names::Resolve, secrets).unwrap();
        let quiet = command.replacen("curl", "curl -q --silent --show-error --noproxy '*'", 1);
        let output = Command::new("bash").args(["-c", &quiet]).output().unwrap();
        assert!(output.status.success(), "{command}: {output:?}");
        assert_eq!(
            received(&output.stdout),
            received(&send(&engine, &collection, "r.toml", &NoSecrets)),
            "{command}"
        );
    }
}
