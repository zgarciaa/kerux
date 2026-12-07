//! `kerux import postman`: the binary itself, its output and its exit
//! codes. What it writes is tested in `kerux-import`.
//!
//! Every import that could reach the keychain has `--no-keychain`: the tests
//! must not leave entries in it.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use xtask::server;

struct Output {
    code: Option<i32>,
    stdout: String,
    stderr: String,
}

fn kerux(args: &[&str]) -> Output {
    let out = Command::new(env!("CARGO_BIN_EXE_kerux"))
        .args(args)
        .env("NO_COLOR", "1")
        .env("NO_PROXY", "*")
        // No keyring: on a Linux desktop it could ask to be unlocked.
        .env("DBUS_SESSION_BUS_ADDRESS", "unix:path=/nonexistent")
        .env("KERUX_SECRET_TOKEN", "t")
        .env("KERUX_SECRET_PASSWORD", "p")
        .env("KERUX_SECRET_X_SHOP_KEY", "k")
        .output()
        .unwrap();
    Output {
        code: out.status.code(),
        stdout: String::from_utf8(out.stdout).unwrap(),
        stderr: String::from_utf8(out.stderr).unwrap(),
    }
}

/// A folder for one test, removed on drop.
struct Scratch(PathBuf);

impl Scratch {
    fn new(test: &str) -> Self {
        let dir = std::env::temp_dir()
            .join("kerux-cli-import")
            .join(format!("{test}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        Scratch(dir)
    }

    fn path(&self, name: &str) -> String {
        self.0.join(name).to_str().unwrap().to_owned()
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn shop() -> String {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../import/tests/fixtures/postman/shop.json")
        .to_str()
        .unwrap()
        .to_owned()
}

#[test]
fn an_imported_collection_runs() {
    let scratch = Scratch::new("runs");
    let folder = scratch.path("shop");
    let out = kerux(&["import", "postman", &shop(), &folder, "--no-keychain"]);
    assert_eq!(out.stderr, "");
    assert_eq!(out.code, Some(0));
    insta::assert_snapshot!("import_shop", out.stdout.replace(&folder, "<folder>"));

    fs::create_dir(Path::new(&folder).join("files")).unwrap();
    fs::write(Path::new(&folder).join("files/a.txt"), "a").unwrap();
    // It goes to a port where nothing listens.
    fs::remove_file(Path::new(&folder).join("auth/basic-2.toml")).unwrap();
    let base_url = format!("base_url=http://{}", server::spawn(0).unwrap());
    let out = kerux(&["run", &folder, "--var", &base_url]);
    assert_eq!(out.code, Some(0), "{}{}", out.stdout, out.stderr);
    assert!(
        out.stdout.contains("\n14 requests: 14 passed"),
        "{}",
        out.stdout
    );
    assert!(
        out.stderr.contains("does not run scripts"),
        "{}",
        out.stderr
    );
}

#[test]
fn possible_secrets_are_asked_about() {
    let scratch = Scratch::new("possible");
    let file = scratch.path("c.json");
    let json = r#"{"info": {"name": "C\u001b[31m"}, "item": [{"name": "R", "request":
        {"url": "http://a/", "header": [{"key": "Cookie", "value": "sid=abc"}]}}]}"#;
    fs::write(&file, json).unwrap();
    let folder = scratch.path("c");
    let import = |args: &[&str]| {
        let mut all = vec!["import", "postman", &file, &folder, "--no-keychain"];
        all.extend(args);
        kerux(&all)
    };
    let out = import(&[]);
    assert_eq!(out.code, Some(2));
    insta::assert_snapshot!("import_possible", out.stderr.replace(&file, "<file>"));
    assert!(!Path::new(&folder).exists());

    let request = || fs::read_to_string(Path::new(&folder).join("r.toml")).unwrap();
    let out = import(&["--possible-secrets", "move"]);
    assert_eq!(out.code, Some(0), "{}", out.stderr);
    assert!(request().contains("{{cookie}}") && !request().contains("abc"));
    // A name cannot write control codes to the terminal.
    assert!(!out.stdout.contains('\x1b'), "{}", out.stdout);

    // The folder is taken now.
    let out = import(&["--possible-secrets", "keep"]);
    assert_eq!(out.code, Some(2));
    assert!(out.stderr.contains("not empty"), "{}", out.stderr);
    fs::remove_dir_all(&folder).unwrap();
    assert_eq!(import(&["--possible-secrets", "keep"]).code, Some(0));
    assert!(request().contains("sid=abc"));
}

#[test]
fn bad_input_exits_2() {
    let scratch = Scratch::new("bad");
    let file = scratch.path("env.json");
    fs::write(&file, r#"{"name": "env", "values": []}"#).unwrap();
    let folder = scratch.path("c");
    for (file, why) in [
        (file.as_str(), "not a Postman collection"),
        ("missing.json", "cannot import missing.json: "),
    ] {
        let out = kerux(&["import", "postman", file, &folder]);
        assert_eq!(out.code, Some(2));
        assert!(out.stderr.contains(why), "{}", out.stderr);
    }
    assert!(!Path::new(&folder).exists());
}
