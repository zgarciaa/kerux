//! Import of `curl` commands (Phase 1, milestone 16). `fixtures/curl/` holds
//! one request of each kind as Chrome and Firefox copy it, for bash and for
//! `cmd`; they follow the escaping code of both browsers (December 2026).

use std::path::Path;

use kerux_core::model::{
    Auth, Body, Method, Param, Part, PartContent, Request, Sensitive, Variables,
};
use kerux_import::curl::{CurlError, Import, parse};

fn request(name: &str, url: &str) -> Request {
    let method = name.split(' ').next().unwrap().to_owned();
    Request {
        name: name.into(),
        description: None,
        method: Method::try_from(method).unwrap(),
        url: url.into(),
        query: Vec::new(),
        headers: Vec::new(),
        variables: Variables::default(),
        auth: Auth::None,
        body: None,
        scripts: Default::default(),
        asserts: Vec::new(),
    }
}

fn params<const N: usize>(params: [(&str, &str); N]) -> Vec<Param> {
    params.map(|(n, v)| Param::new(n, v)).to_vec()
}

fn bearer(token: &str) -> Auth {
    Auth::Bearer {
        token: Sensitive::new(token),
    }
}

fn basic(username: &str, password: &str) -> Auth {
    Auth::Basic {
        username: username.into(),
        password: Sensitive::new(password),
    }
}

fn text(content: &str, content_type: &str) -> Option<Body> {
    Some(Body::Text {
        content: content.into(),
        content_type: Some(content_type.into()),
    })
}

/// A command that says nothing Kerux leaves out.
fn clean(command: &str) -> Request {
    let Import { request, warnings } = parse(command).unwrap_or_else(|e| panic!("{command}: {e}"));
    assert_eq!(warnings, [""; 0], "{command}");
    request
}

/// The request, and the only warning it gives.
fn warned(command: &str) -> (Request, String) {
    let Import { request, warnings } = parse(command).unwrap_or_else(|e| panic!("{command}: {e}"));
    assert_eq!(warnings.len(), 1, "{command}: {warnings:?}");
    (request, warnings.into_iter().next().unwrap())
}

fn fixture(name: &str) -> Import {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/curl")
        .join(name);
    parse(&std::fs::read_to_string(path).unwrap()).unwrap()
}

#[test]
fn browsers_get() {
    for name in ["chrome", "firefox"] {
        for shell in ["bash", "cmd"] {
            let got = fixture(&format!("{name}-get-{shell}.txt"));
            let want = Request {
                query: params([
                    ("page", "2"),
                    ("tags[]", "a b"),
                    ("q", "100%"),
                    ("sort", "-date"),
                ]),
                headers: params([
                    ("Accept", "application/json, text/plain, */*"),
                    ("User-Agent", "Mozilla/5.0 (X11; Linux x86_64)"),
                    ("sec-ch-ua", r#""Chromium";v="142", "Not_A Brand";v="99""#),
                    ("Cookie", "session=abc%3D; theme=dark"),
                ]),
                ..request("GET /v1/items", "https://api.example.com/v1/items")
            };
            assert_eq!(got.request, want, "{name} {shell}");
            // Chrome's fixture has `--insecure`.
            assert_eq!(got.warnings.len(), usize::from(name == "chrome"));
        }
    }
}

#[test]
fn browsers_json() {
    for (name, user, warnings) in [
        ("chrome-json-bash.txt", "José 😀", 0),
        ("firefox-json-cmd.txt", "José 😀", 0),
        // `\xe9` is not UTF-8.
        ("firefox-json-bash.txt", "José 😀", 1),
        // Chrome writes a space for what is not ASCII.
        ("chrome-json-cmd.txt", "Jos    ", 0),
    ] {
        let got = fixture(name);
        let want = Request {
            headers: params([("X-Path", r"C:\tmp\")]),
            auth: bearer("example-token"),
            body: Some(Body::Json {
                content: format!(
                    "{{\n  \"name\": \"{user}\",\n  \"note\": {}\n}}",
                    r#""it's \"100%\" <b>&amp;</b> $HOME ^ %PATH% !""#
                ),
            }),
            ..request("PUT /v1/users/7", "https://api.example.com/v1/users/7")
        };
        assert_eq!(got.request, want, "{name}");
        assert_eq!(got.warnings.len(), warnings, "{name}");
    }
}

#[test]
fn browsers_form() {
    for name in ["chrome", "firefox"] {
        for shell in ["bash", "cmd"] {
            let got = fixture(&format!("{name}-form-{shell}.txt"));
            let want = Request {
                headers: params([
                    (
                        "Content-Type",
                        "application/x-www-form-urlencoded; charset=UTF-8",
                    ),
                    ("Origin", "https://example.com"),
                ]),
                body: Some(Body::Form {
                    fields: params([
                        ("user", "ada@example.com"),
                        ("pass", "a b&c"),
                        ("remember", ""),
                    ]),
                }),
                ..request("POST /login", "https://example.com/login")
            };
            assert_eq!(got.request, want, "{name} {shell}");
            assert_eq!(got.warnings, [""; 0]);
        }
    }
}

/// A multipart body copied from a browser is text with its boundary.
#[test]
fn browsers_multipart() {
    for (name, boundary) in [
        ("chrome", "----WebKitFormBoundaryAbC123"),
        ("firefox", "----geckoformboundary1a2b"),
    ] {
        let got = fixture(&format!("{name}-multipart-bash.txt"));
        let want = Request {
            body: text(
                &format!(
                    "--{boundary}\r\nContent-Disposition: form-data; name=\"title\"\r\n\r\n\
                     Weekly report\r\n--{boundary}--\r\n"
                ),
                &format!("multipart/form-data; boundary={boundary}"),
            ),
            ..request("POST /upload", "https://example.com/upload")
        };
        assert_eq!(got.request, want, "{name}");
        assert_eq!(got.warnings, [""; 0]);
    }
}

#[test]
fn methods() {
    for (command, method) in [
        ("curl http://h", "GET"),
        ("curl -XDELETE http://h", "DELETE"),
        ("curl -sSLX PATCH http://h", "PATCH"),
        ("curl --request=PUT http://h", "PUT"),
        ("curl -I http://h", "HEAD"),
        ("curl -d a=1 http://h", "POST"),
        ("curl -F a=1 http://h", "POST"),
        ("curl -G -d a=1 http://h", "GET"),
        ("curl -d '' http://h", "POST"),
        ("/usr/bin/curl http://h", "GET"),
        ("CURL.EXE http://h", "GET"),
    ] {
        assert_eq!(clean(command).method.as_str(), method, "{command}");
    }
}

#[test]
fn urls() {
    for (command, name, url, query) in [
        (
            "curl example.com",
            "GET example.com",
            "http://example.com",
            params([]),
        ),
        (
            "curl --url h:8080/a/#top",
            "GET /a/",
            "http://h:8080/a/",
            params([]),
        ),
        ("curl -- http://h/", "GET h", "http://h/", params([])),
        (
            "curl '{{base}}/a?x={{y}}'",
            "GET /a",
            "{{base}}/a",
            params([("x", "{{y}}")]),
        ),
        (
            "curl 'h/?u=http://x/'",
            "GET h",
            "http://h/",
            params([("u", "http://x/")]),
        ),
        ("curl 'http://h/?'", "GET h", "http://h/", params([])),
        // Text that looks like a variable but is encoded, or escaped for curl.
        (
            "curl 'http://h/?a=%7B%7Bb%7D%7D'",
            "GET h",
            "http://h/",
            params([("a", r"\{{b}}")]),
        ),
        (
            r"curl 'http://h/?a=\{\{b\}\}'",
            "GET h",
            "http://h/",
            params([("a", r"\{{b}}")]),
        ),
        (
            "curl 'http://[::1]:80/?a[]=1'",
            "GET [::1]:80",
            "http://[::1]:80/",
            params([("a[]", "1")]),
        ),
        // What params cannot say stays in the URL.
        (
            "curl 'http://h/a?b=%E9&c'",
            "GET /a",
            "http://h/a?b=%E9&c",
            params([]),
        ),
    ] {
        let got = clean(command);
        assert_eq!((&*got.name, &*got.url), (name, url), "{command}");
        assert_eq!(got.query, query, "{command}");
    }
    let got = clean("curl -G 'http://h/?a=1' -d b=2 -d c=x+y --data-urlencode 'd=&{{v}} é'");
    let want = [("a", "1"), ("b", "2"), ("c", "x y"), ("d", "&{{v}} é")];
    assert_eq!(got.query, params(want));
    assert_eq!(got.body, None);

    for glob in ["http://h/[1-9]", "http://h/[a-z:2]", "http://h/{a,b}"] {
        let (got, warning) = warned(&format!("curl '{glob}'"));
        assert_eq!(got.url, glob);
        assert!(warning.contains("not expanded"), "{warning}");
        clean(&format!("curl -g '{glob}'"));
    }
}

#[test]
fn headers() {
    let got = clean(
        "curl http://h -H 'X-A:  1 ' -H 'X-B;' -H 'Expect:' -H 'X-Url: http://x' \
         -H 'Accept-Encoding: gzip, zstd' -H 'Content-Length: 0' -A agent -e 'http://r;auto' \
         -b a=1 -b 'b=2; c=3'",
    );
    let want = [
        ("X-A", "1"),
        ("X-B", ""),
        ("X-Url", "http://x"),
        ("User-Agent", "agent"),
        ("Referer", "http://r"),
        ("Cookie", "a=1; b=2; c=3"),
    ];
    assert_eq!(got.headers, params(want));

    // `-H` wins, also when it takes the header out.
    let got = clean("curl http://h -H 'cookie: z=9' -b a=1 -H 'user-agent:' -A agent");
    assert_eq!(got.headers, params([("cookie", "z=9")]));
    // Only `--compressed` and zstd take `Accept-Encoding` out.
    let got = clean("curl http://h -H 'Accept-Encoding: identity'");
    assert_eq!(got.headers, params([("Accept-Encoding", "identity")]));
    let got = clean("curl --compressed http://h -H 'Accept-Encoding: gzip'");
    assert_eq!(got.headers, params([]));
}

#[test]
fn auth() {
    for (arguments, auth) in [
        ("http://h -u ada:pa:ss", basic("ada", "pa:ss")),
        (
            "http://h -u '{{user}}:{{password}}'",
            basic("{{user}}", "{{password}}"),
        ),
        ("http://ada:p%40ss@h/", basic("ada", "p@ss")),
        ("http://ada:1@h/ -u bob:2", basic("bob", "2")),
        ("http://h -H 'authorization: bearer abc'", bearer("abc")),
        (
            "http://h -H 'Authorization: Bearer {{token}}'",
            bearer("{{token}}"),
        ),
        // ada:{{x}}
        (
            "http://h -H 'Authorization: Basic YWRhOnt7eH19'",
            basic("ada", r"\{{x}}"),
        ),
        (
            "http://h -H 'Authorization: Bearer abc' -u ada:1",
            bearer("abc"),
        ),
        ("http://h --oauth2-bearer abc -u ada:1", bearer("abc")),
        ("http://h -H 'Authorization:' -u ada:1", Auth::None),
    ] {
        let got = clean(&format!("curl {arguments}"));
        assert_eq!(got.auth, auth, "{arguments}");
        assert_eq!(got.headers, params([]), "{arguments}");
        assert!(!got.url.contains('@'), "{arguments}");
    }
    // No auth of Kerux sends these: they stay as headers.
    for value in [
        "Digest a=1",
        "token abc",
        "Basic ???",
        "Basic YWRh",
        "Basic YWRhOjE",
    ] {
        let got = clean(&format!(
            "curl http://h -H 'Authorization: {value}' -u ada:1"
        ));
        assert_eq!(got.headers, params([("Authorization", value)]));
        assert_eq!(got.auth, Auth::None);
    }
    assert_eq!(warned("curl http://h -u ada").0.auth, basic("ada", ""));
    assert_eq!(warned("curl http://h --digest -u ada:1").0.auth, Auth::None);
}

#[test]
fn data() {
    let form = |fields| Some(Body::Form { fields });
    let json = |content: &str| {
        Some(Body::Json {
            content: content.into(),
        })
    };
    const FORM: &str = "application/x-www-form-urlencoded";
    for (arguments, headers, body) in [
        (
            "-d a=1 --data b=x+y",
            params([]),
            form(params([("a", "1"), ("b", "x y")])),
        ),
        (
            "--data-urlencode 'a=x &{{v}}' --data-raw b=@c",
            params([]),
            form(params([("a", "x &{{v}}"), ("b", "@c")])),
        ),
        ("--data-urlencode 'a b'", params([]), text("a%20b", FORM)),
        ("--data-urlencode '=a=b'", params([]), text("a%3Db", FORM)),
        ("-d ''", params([]), form(params([]))),
        // Without a `Content-Type` curl says it is a form, whatever it is.
        (r#"-d '{"a":1}'"#, params([]), text(r#"{"a":1}"#, FORM)),
        (
            "-H 'Content-Type: application/json' -d '{}'",
            params([]),
            json("{}"),
        ),
        (
            "-H 'content-type: application/json; charset=utf-8' --data-binary '{}'",
            params([("content-type", "application/json; charset=utf-8")]),
            json("{}"),
        ),
        (
            "-H 'Content-Type: application/problem+json' -d '{}'",
            params([("Content-Type", "application/problem+json")]),
            json("{}"),
        ),
        (
            "--json '{' --json '}'",
            params([("Accept", "application/json")]),
            json("{}"),
        ),
        (
            "-H 'Content-Type: text/xml' -d '<a/>'",
            params([("Content-Type", "text/xml")]),
            Some(Body::Xml {
                content: "<a/>".into(),
            }),
        ),
        (
            "-H 'Content-Type: text/csv' -d a,b",
            params([]),
            text("a,b", "text/csv"),
        ),
        (
            "-H 'Content-Type: text/plain; charset=utf-8' -d a",
            params([]),
            Some(Body::Text {
                content: "a".into(),
                content_type: None,
            }),
        ),
    ] {
        let got = clean(&format!("curl http://h {arguments}"));
        assert_eq!(got.headers, headers, "{arguments}");
        assert_eq!(got.body, body, "{arguments}");
    }
}

#[test]
fn files() {
    let file = |path: &str, content_type: Option<&str>| {
        Some(Body::File {
            path: path.into(),
            content_type: content_type.map(Into::into),
        })
    };
    let (got, warning) =
        warned("curl http://h -H 'Content-Type: text/csv' --data-binary @files/a.csv");
    assert_eq!(got.body, file("files/a.csv", Some("text/csv")));
    assert_eq!(got.headers, params([]));
    assert!(warning.contains("`files/a.csv`"), "{warning}");
    let (got, _) =
        warned("curl http://h -H 'Content-Type: application/octet-stream' --data-binary @a");
    assert_eq!(got.body, file("a", None));

    // Line breaks taken out, and where the file is.
    let got = parse("curl http://h -d @a").unwrap();
    let form = Some("application/x-www-form-urlencoded");
    assert_eq!((got.request.body, got.warnings.len()), (file("a", form), 2));
    // Only one file fits in a body, and none next to text.
    let got = parse("curl http://h --data-binary @a --data-binary @b").unwrap();
    assert_eq!((got.request.body, got.warnings.len()), (file("a", form), 2));
    let (got, _) = warned("curl http://h --data-binary @a -d b=1");
    assert_eq!(
        got.body,
        Some(Body::Form {
            fields: params([("b", "1")])
        })
    );
    let (got, _) = warned("curl http://h -d @-");
    assert_eq!(got.body, None);
}

#[test]
fn forms() {
    let part = |name: &str, content, content_type: Option<&str>| Part {
        name: name.into(),
        content,
        content_type: content_type.map(Into::into),
        enabled: true,
    };
    let value = |text: &str| PartContent::Text(text.into());
    let got = clean(
        "curl http://h -H 'Content-Type: multipart/form-data' -F 'a= x ' --form-string 'b=@x;y' \
         -F 'c={};type=application/json'",
    );
    let parts = vec![
        part("a", value("x"), None),
        part("b", value("@x;y"), None),
        part("c", value("{}"), Some("application/json")),
    ];
    assert_eq!(got.body, Some(Body::Multipart { parts }));
    assert_eq!(got.headers, params([]));

    // In `cmd` a path has backslashes; in a collection it does not.
    let (got, warning) = warned("curl ^\"http://h^\" -F \"f=@d\\a.png\"");
    let parts = vec![part(
        "f",
        PartContent::File("d/a.png".into()),
        Some("image/png"),
    )];
    assert_eq!(got.body, Some(Body::Multipart { parts }));
    assert!(warning.contains("`d/a.png`"), "{warning}");
}

/// What Kerux does not know or cannot do is a warning that names the option,
/// takes its value with it and does not show it.
#[test]
fn other_options_are_warnings() {
    for (options, named) in [
        ("-k", "--insecure"),
        ("--insecure", "--insecure"),
        ("--not-an-option", "--not-an-option"),
        ("-@", "-@"),
        ("-x http://proxy", "--proxy"),
        ("--proxy-user ada:s3cr3t", "--proxy-user"),
        ("--connect-timeout 5", "--connect-timeout"),
        ("-T file", "--upload-file"),
        ("-b cookies.txt", "--cookie"),
        ("-H @headers.txt", "--header"),
        ("--data-urlencode a@b", "--data-urlencode"),
        ("-H 'Transfer-Encoding: chunked'", "Transfer-Encoding"),
    ] {
        let (got, warning) = warned(&format!("curl {options} http://h/a"));
        assert_eq!(got, request("GET /a", "http://h/a"), "{options}");
        assert!(warning.contains(named), "{options}: {warning}");
        assert!(!warning.contains("s3cr3t"), "{warning}");
    }
    for command in [
        "curl http://h/a http://h/b",
        "curl http://h/a --next http://h/b -d x",
        "curl http://h/a | jq .",
    ] {
        assert_eq!(warned(command).0, request("GET /a", "http://h/a"));
    }
    clean("curl -fsSLvi -o out.json -w '%{http_code}' --http2 --compressed http://h");
}

#[test]
fn texts_that_are_not_a_command() {
    for (text, error) in [
        ("", CurlError::NotCurl),
        ("wget http://h", CurlError::NotCurl),
        ("http://h", CurlError::NotCurl),
        ("curl", CurlError::NoUrl),
        ("curl ''", CurlError::NoUrl),
        ("curl http://h -H", CurlError::MissingValue("-H".into())),
        (
            "curl http://h --data",
            CurlError::MissingValue("--data".into()),
        ),
        ("curl 'http://h", CurlError::UnclosedQuote('\'')),
    ] {
        assert_eq!(parse(text), Err(error), "{text}");
    }
    assert!(matches!(
        parse("curl -X 'A B' http://h"),
        Err(CurlError::Method(_))
    ));
}
