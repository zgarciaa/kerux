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

/// For `examples/basic`.
const SCRIPTS_WARNING: &str =
    "warning: this version does not run scripts: collection.toml and 2 more
";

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
    assert_eq!(out.stderr, SCRIPTS_WARNING);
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

/// Runs with a JUnit report in a file: the output and the report, which
/// the schema accepts.
fn kerux_junit(test: &str, collection: &Path, args: &[&str]) -> (Output, String) {
    let dir = Scratch::new(&format!("{test}-report"), &[]);
    let path = dir.0.join("report.xml");
    // A longer, older report is replaced.
    fs::write(&path, "old".repeat(10_000)).unwrap();
    let report = ["--reporter", "junit", "--output", path.to_str().unwrap()];
    let out = kerux(collection, &[args, &report].concat());
    let xml = fs::read_to_string(&path).unwrap();
    for secret in [API_TOKEN, API_KEY, PASSWORD] {
        assert!(!xml.contains(secret), "{xml}");
    }
    check_schema(&path);
    (out, xml)
}

/// Checks a report against the schema of Jenkins's xunit plugin with
/// `xmllint`. Without it the check is left out, except on the Linux and
/// macOS CI runners.
fn check_schema(report: &Path) {
    let schema = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/junit-10.xsd");
    let result = Command::new("xmllint")
        .args(["--noout", "--nonet", "--schema"])
        .arg(schema)
        .arg(report)
        .output();
    match result {
        Ok(out) => assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        ),
        Err(error) => {
            let required = cfg!(unix) && std::env::var_os("CI").is_some();
            assert!(!required, "xmllint: {error}");
            eprintln!("not checked against the schema: xmllint: {error}");
        }
    }
}

/// `xml` with the server's address and the times as fixed words.
fn stable_xml(xml: &str, addr: SocketAddr) -> String {
    let xml = xml.replace(&addr.to_string(), "<server>");
    let mut parts = xml.split(" time=\"");
    let mut out = parts.next().unwrap().to_owned();
    for part in parts {
        let (time, rest) = part.split_once('"').unwrap();
        let (_, decimals) = time.split_once('.').unwrap();
        assert!(time.parse::<f64>().is_ok() && decimals.len() == 3, "{time}");
        out += " time=\"<time>\"";
        out += rest;
    }
    out
}

#[test]
fn junit_reports_examples_basic() {
    let addr = server::spawn(0).unwrap();
    let base_url = base_url(addr);
    let args = ["--env", "ci", "--var", &base_url];
    let (out, xml) = kerux_junit("junit-basic", &examples_basic(), &args);
    assert_eq!(out.stderr, SCRIPTS_WARNING);
    // The same output as without a report.
    insta::assert_snapshot!("examples_basic", stable(&out.stdout, addr));
    insta::assert_snapshot!("junit_examples_basic", stable_xml(&xml, addr));
    assert_eq!(out.code, Some(0));
}

#[test]
fn junit_tells_failures_from_errors() {
    let addr = server::spawn(0).unwrap();
    let scratch = failing("junit-failing");
    let (out, xml) = kerux_junit("junit-failing", &scratch.0, &["--var", &base_url(addr)]);
    insta::assert_snapshot!("junit_failing", stable_xml(&xml, addr));
    assert_eq!(out.code, Some(1));
}

#[test]
fn junit_skips_what_bail_left_out() {
    let addr = server::spawn(0).unwrap();
    let scratch = failing("junit-bail");
    let args = ["--bail", "--var", &base_url(addr)];
    let (out, xml) = kerux_junit("junit-bail", &scratch.0, &args);
    insta::assert_snapshot!("junit_bail", stable_xml(&xml, addr));
    assert_eq!(out.code, Some(1));
}

#[test]
fn junit_escapes_names_and_values() {
    let addr = server::spawn(0).unwrap();
    let request = "name = \"<b> & \\\"q\\\" \\u0007ñ\"\nmethod = \"GET\"\n\
                   url = \"{{base_url}}/echo\"\n\n\
                   [[asserts]]\njsonpath = \"$.method\"\nequals = \"<&>\\u0007\"\n";
    let scratch = Scratch::new("junit-escape", &[("a.toml", request)]);
    let (out, xml) = kerux_junit("junit-escape", &scratch.0, &["--var", &base_url(addr)]);
    assert_eq!(out.code, Some(1), "{}", out.stderr);
    assert!(
        xml.contains("name=\"&lt;b&gt; &amp; &quot;q&quot; \u{fffd}ñ\""),
        "{xml}"
    );
    assert!(xml.contains("&lt;&amp;&gt;"), "{xml}");
}

#[test]
fn junit_without_an_output_goes_alone_to_stdout() {
    let addr = server::spawn(0).unwrap();
    let scratch = Scratch::new("junit-stdout", &[("a.toml", OK)]);
    let args = ["--reporter", "junit", "--var", &base_url(addr)];
    let out = kerux(&scratch.0, &args);
    assert_eq!(out.code, Some(0), "{}", out.stderr);
    assert!(out.stdout.starts_with("<?xml "), "{}", out.stdout);
    assert!(out.stdout.ends_with("</testsuites>\n"), "{}", out.stdout);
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
    let ok = Scratch::new("bad-output", &[("a.toml", OK)]);
    let missing = scratch.0.join("nope");
    let nowhere = missing.join("report.xml");
    let nowhere = nowhere.to_str().unwrap();
    let cases: [(&Path, &[&str], &str); 12] = [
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
        (&scratch.0, &["--reporter", "tap"], "invalid value 'tap'"),
        (
            &scratch.0,
            &["--output", "report.xml"],
            "--reporter <format>",
        ),
        (
            &ok.0,
            &["--reporter", "junit", "--output", nowhere],
            "cannot write the report to ",
        ),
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
