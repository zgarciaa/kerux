//! `kerux run` against bench-server: the binary itself, its output and its
//! exit codes.
//!
//! Output is compared with `tests/snapshots/`. After a change that is
//! meant, `INSTA_UPDATE=always cargo test -p kerux-cli` rewrites them.

use std::fs;
use std::net::{SocketAddr, TcpListener};
use std::path::{Path, PathBuf};
use std::process::Command;

use xtask::server;

const API_TOKEN: &str = "s3cr3t-token";
const API_KEY: &str = "s3cr3t-key";
const PASSWORD: &str = "s3cr3t-password";

struct Output {
    code: Option<i32>,
    stdout: String,
    stderr: String,
}

/// `kerux run <collection> <args>`, with the secrets of `examples/basic`.
fn kerux(collection: &Path, args: &[&str]) -> Output {
    let out = Command::new(env!("CARGO_BIN_EXE_kerux"))
        .arg("run")
        .arg(collection)
        .args(args)
        .env("NO_COLOR", "1")
        .env("NO_PROXY", "*")
        // No keyring: on a Linux desktop it could ask to be unlocked.
        .env("DBUS_SESSION_BUS_ADDRESS", "unix:path=/nonexistent")
        .env("KERUX_SECRET_API_TOKEN", API_TOKEN)
        .env("KERUX_SECRET_API_KEY", API_KEY)
        .env("CI_ADMIN_PASSWORD", PASSWORD)
        .output()
        .unwrap();
    let output = Output {
        code: out.status.code(),
        stdout: String::from_utf8(out.stdout).unwrap(),
        stderr: String::from_utf8(out.stderr).unwrap(),
    };
    for secret in [API_TOKEN, API_KEY, PASSWORD] {
        assert!(!output.stdout.contains(secret), "{}", output.stdout);
        assert!(!output.stderr.contains(secret), "{}", output.stderr);
    }
    output
}

fn base_url(addr: SocketAddr) -> String {
    format!("base_url=http://{addr}")
}

/// `text` with the server's address and the measured times, which have
/// decimals, as fixed words.
fn stable(text: &str, addr: SocketAddr) -> String {
    let text = text.replace(&addr.to_string(), "<server>");
    let mut out = String::new();
    let mut parts = text.split(" ms").peekable();
    while let Some(part) = parts.next() {
        if parts.peek().is_none() {
            out.push_str(part);
            break;
        }
        let number = part.trim_end_matches(|c: char| c.is_ascii_digit() || c == '.');
        if part[number.len()..].contains('.') {
            out.push_str(number);
            out.push_str("<time>");
        } else {
            out.push_str(part);
            out.push_str(" ms");
        }
    }
    out
}

fn examples_basic() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/basic")
}

/// A collection written for one test, removed on drop.
struct Scratch(PathBuf);

impl Scratch {
    /// `files` are path and text; `collection.toml` is added.
    fn new(test: &str, files: &[(&str, &str)]) -> Self {
        let dir = std::env::temp_dir()
            .join("kerux-cli-run")
            .join(format!("{test}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let collection = "version = 1\nid = \"5d0c4a52-8f0e-4b57-9c53-1f6f0a7be214\"\n\
                          name = \"Scratch\"\n\n[variables]\napi_key = { secret = true }\n";
        for (path, text) in [("collection.toml", collection)].iter().chain(files) {
            let path = dir.join(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, text).unwrap();
        }
        Scratch(dir)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

const OK: &str = "name = \"Ok\"\nmethod = \"GET\"\nurl = \"{{base_url}}/echo\"\n\n\
                  [[asserts]]\nstatus = 200\n";
/// Its key comes back in the failed assert's actual value.
const WRONG: &str = "name = \"Wrong\"\nmethod = \"GET\"\n\
                     url = \"{{base_url}}/echo?key={{api_key}}\"\n\n\
                     [[asserts]]\nstatus = [201, 204]\n\n\
                     [[asserts]]\njsonpath = \"$.method\"\nequals = \"GET\"\n\n\
                     [[asserts]]\njsonpath = \"$.uri\"\nequals = \"/\"\n";
const UNRESOLVED: &str = "name = \"Unresolved\"\nmethod = \"GET\"\n\
                          url = \"{{base_url}}/echo?page={{page}}\"\n";
const BROKEN: &str = "name = \"Broken\"\nmethod = 1\n";

/// Two requests that fail between two that pass.
fn failing(test: &str) -> Scratch {
    Scratch::new(
        test,
        &[
            ("a.toml", OK),
            ("b/wrong.toml", WRONG),
            ("c.toml", UNRESOLVED),
            ("d.toml", OK),
        ],
    )
}

#[test]
fn examples_basic_passes() {
    let addr = server::spawn(0).unwrap();
    let out = kerux(
        &examples_basic(),
        &["--env", "ci", "--var", &base_url(addr)],
    );
    assert_eq!(out.stderr, "");
    insta::assert_snapshot!("examples_basic", stable(&out.stdout, addr));
    assert_eq!(out.code, Some(0));
}

#[test]
fn a_failed_assert_or_request_exits_1() {
    let addr = server::spawn(0).unwrap();
    let scratch = failing("failing");
    let out = kerux(&scratch.0, &["--var", &base_url(addr)]);
    assert_eq!(out.stderr, "");
    insta::assert_snapshot!("failing", stable(&out.stdout, addr));
    assert_eq!(out.code, Some(1));
}

#[test]
fn bail_stops_at_the_first_failure() {
    let addr = server::spawn(0).unwrap();
    let scratch = failing("bail");
    let out = kerux(&scratch.0, &["--bail", "--var", &base_url(addr)]);
    insta::assert_snapshot!("bail", stable(&out.stdout, addr));
    assert_eq!(out.code, Some(1));
}

#[test]
fn a_request_without_an_answer_exits_1() {
    // A port that was free a moment ago.
    let addr = TcpListener::bind("127.0.0.1:0")
        .and_then(|listener| listener.local_addr())
        .unwrap();
    let scratch = Scratch::new("refused", &[("a.toml", OK)]);
    let out = kerux(&scratch.0, &["--var", &base_url(addr)]);
    // The rest of the message comes from the OS.
    assert!(
        out.stdout.contains("ERROR cannot connect: "),
        "{}",
        out.stdout
    );
    assert_eq!(out.code, Some(1));
}

#[test]
fn folder_runs_only_that_subtree() {
    let addr = server::spawn(0).unwrap();
    let base_url = base_url(addr);
    for folder in ["users", "users/"] {
        let args = ["--env", "ci", "--var", &base_url, "--folder", folder];
        let out = kerux(&examples_basic(), &args);
        assert_eq!(out.code, Some(0), "{}", out.stdout);
        assert!(out.stdout.contains("\n4 requests: 4 passed"));
        assert!(!out.stdout.contains("get-items.toml"));
        assert!(!out.stdout.contains("admin/"));
    }
}

#[test]
fn var_wins_over_the_request() {
    let addr = server::spawn(0).unwrap();
    let request = "name = \"R\"\nmethod = \"GET\"\nurl = \"{{base_url}}/echo?v={{v}}&k={{api_key}}\"\n\n\
                   [variables]\nv = \"request\"\n\n\
                   [[asserts]]\njsonpath = \"$.uri\"\ncontains = \"v=cli&\"\n";
    let scratch = Scratch::new("var", &[("a.toml", request)]);
    let base_url = base_url(addr);
    let args = ["--var", &base_url, "--var", "v=cli", "--var", "api_key=k3y"];
    let out = kerux(&scratch.0, &args);
    assert_eq!(out.code, Some(0), "{}", out.stdout);
    // A secret stays one when it is given here.
    assert!(out.stdout.contains("/echo?v=cli&k=***  200 OK"));
    assert!(!out.stdout.contains("k3y"));
}

#[test]
fn allow_unresolved_sends_the_braces() {
    let addr = server::spawn(0).unwrap();
    let scratch = Scratch::new("unresolved", &[("a.toml", UNRESOLVED)]);
    let base_url = base_url(addr);
    assert_eq!(kerux(&scratch.0, &["--var", &base_url]).code, Some(1));
    let out = kerux(&scratch.0, &["--allow-unresolved", "--var", &base_url]);
    assert_eq!(out.code, Some(0), "{}", out.stdout);
    assert!(out.stdout.contains("/echo?page={{page}}  200 OK"));
}

#[test]
fn cookies_last_for_the_run() {
    let addr = server::spawn(0).unwrap();
    let log_in = "name = \"Log in\"\nmethod = \"GET\"\n\
                  url = \"{{base_url}}/respond?header=Set-Cookie:sid=1%3B%20Path=/\"\n";
    let me = "name = \"Me\"\nmethod = \"GET\"\nurl = \"{{base_url}}/echo\"\n\n\
              [[asserts]]\njsonpath = \"$.headers[?@[0] == 'cookie'][1]\"\nequals = \"sid=1\"\n";
    let scratch = Scratch::new("cookies", &[("a.toml", log_in), ("b.toml", me)]);
    let out = kerux(&scratch.0, &["--var", &base_url(addr)]);
    assert_eq!(out.code, Some(0), "{}", out.stdout);
}

#[test]
fn bad_input_exits_2_and_sends_nothing() {
    let scratch = Scratch::new(
        "bad-input",
        &[
            ("a.toml", OK),
            ("b/broken.toml", BROKEN),
            ("environments/old.toml", "name = 1\n"),
        ],
    );
    let missing = scratch.0.join("nope");
    let cases: [(&Path, &[&str], &str); 9] = [
        (&missing, &[], "not found"),
        (
            &scratch.0.join("b"),
            &[],
            "not a Kerux collection (no collection.toml)",
        ),
        (&scratch.0, &[], "b/broken.toml:2:10: "),
        (
            &scratch.0,
            &["--env", "ci"],
            "the collection has no environment `ci`",
        ),
        (
            &scratch.0,
            &["--env", "old", "--folder", "b"],
            "environments/old.toml:1:8: ",
        ),
        (
            &scratch.0,
            &["--folder", "nope"],
            "the collection has no folder `nope`",
        ),
        (&scratch.0, &["--nope"], "unexpected argument '--nope'"),
        (&scratch.0, &["--var", "page"], "write it as key=value"),
        (&scratch.0, &["--var", "1=2"], "`1` is not a variable name"),
    ];
    for (collection, args, message) in cases {
        let out = kerux(collection, args);
        assert_eq!(out.code, Some(2), "{args:?}: {}", out.stderr);
        assert_eq!(out.stdout, "", "{args:?}");
        assert!(out.stderr.contains(message), "{args:?}: {}", out.stderr);
    }
}

#[test]
fn a_broken_file_outside_the_folder_is_a_warning() {
    let addr = server::spawn(0).unwrap();
    let scratch = Scratch::new("outside", &[("a/ok.toml", OK), ("b/broken.toml", BROKEN)]);
    let out = kerux(&scratch.0, &["--folder", "a", "--var", &base_url(addr)]);
    assert_eq!(out.code, Some(0), "{}", out.stderr);
    assert!(
        out.stderr
            .starts_with("warning: not part of this run: b/broken.toml:2:10: "),
        "{}",
        out.stderr
    );
}
