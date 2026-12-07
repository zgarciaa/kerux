//! The two sides of `perf-bench --scenario cli-overhead`. One `curl`
//! invocation (Phase 1 milestone 2) fetches the same URL [`REQUESTS`] times
//! over one kept-alive connection, and one `kerux run` (milestone 14) runs a
//! collection with as many copies of that request. Each is timed as a whole,
//! process startup included once ([Q8](../../../docs/open-questions.md#q8)).
//!
//! The URLs go in a config file (`-K`), not on the command line: 1,000 URLs
//! come close to Windows' 32 K command-line limit. `--write-out` reports
//! each transfer's status and new connections on stderr, so the run fails
//! if a request was not a `200` or curl opened more than one connection.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

/// Requests per timed run, on each side.
pub const REQUESTS: usize = 1000;

/// Per transfer, on stderr: `<status> <new connections>`.
const WRITE_OUT: &str = r"%{stderr}%{http_code} %{num_connects}\n";

/// A curl config file that lists the URL `n` times, removed on drop.
pub struct ConfigFile(PathBuf);

impl ConfigFile {
    pub fn write(url: &str, n: usize) -> Result<Self, String> {
        let path =
            std::env::temp_dir().join(format!("kerux-cli-overhead-{}.curlrc", std::process::id()));
        std::fs::write(&path, config_text(url, n))
            .map_err(|err| format!("cannot write {}: {err}", path.display()))?;
        Ok(ConfigFile(path))
    }

    pub fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for ConfigFile {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

/// `url = "<url>"`, `n` lines. The URLs this module gets have no `"` or `\`.
fn config_text(url: &str, n: usize) -> String {
    assert!(
        !url.contains(['"', '\\']),
        "a URL that needs escaping: {url}"
    );
    format!("url = \"{url}\"\n").repeat(n)
}

/// `curl --version`'s first line.
pub fn version(curl: &str) -> Result<String, String> {
    let out = Command::new(curl)
        .arg("--version")
        .output()
        .map_err(|err| format!("cannot run `{curl}`: {err}"))?;
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .next()
        .filter(|line| out.status.success() && line.starts_with("curl "))
        .map(str::to_owned)
        .ok_or_else(|| format!("`{curl} --version` did not print a curl version"))
}

/// Runs curl once over the config file and times it.
pub fn run(curl: &str, config: &ConfigFile, n: usize) -> Result<Duration, String> {
    let mut cmd = Command::new(curl);
    // `-q` (first) skips the user's .curlrc; `--noproxy *` keeps a proxy
    // from the environment off the loopback requests.
    cmd.args(["-q", "--silent", "--show-error", "--noproxy", "*"])
        .args(["--write-out", WRITE_OUT, "--config"])
        .arg(config.path())
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped());
    let start = Instant::now();
    let out = cmd
        .output()
        .map_err(|err| format!("cannot run `{curl}`: {err}"))?;
    let elapsed = start.elapsed();
    let stderr = String::from_utf8_lossy(&out.stderr);
    if !out.status.success() {
        return Err(format!("curl failed ({}): {}", out.status, stderr.trim()));
    }
    match check_write_out(&stderr, n)? {
        1 => Ok(elapsed),
        connects => Err(format!(
            "curl opened {connects} connections, not 1: the scenario measures one \
             kept-alive connection (Q8)"
        )),
    }
}

/// Runs `kerux run` once over the collection of `n` requests and times it.
/// `connections` counts those bench-server has accepted.
pub fn run_kerux(
    exe: &Path,
    collection: &Path,
    n: usize,
    connections: &AtomicUsize,
) -> Result<Duration, String> {
    let before = connections.load(Ordering::SeqCst);
    let mut cmd = Command::new(exe);
    cmd.arg("run")
        .arg(collection)
        .env("NO_PROXY", "*")
        .stdin(Stdio::null());
    let start = Instant::now();
    let out = cmd
        .output()
        .map_err(|err| format!("cannot run {}: {err}", exe.display()))?;
    let elapsed = start.elapsed();
    let stdout = String::from_utf8_lossy(&out.stdout);
    let ok = stdout
        .lines()
        .filter(|line| line.contains("  200 OK  "))
        .count();
    if !out.status.success() || ok != n {
        return Err(format!(
            "kerux run got {ok} responses with status 200, not {n} ({}): {}",
            out.status,
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    match connections.load(Ordering::SeqCst) - before {
        1 => Ok(elapsed),
        opened => Err(format!(
            "kerux run opened {opened} connections, not 1: the scenario measures one \
             kept-alive connection (Q8)"
        )),
    }
}

/// Checks `n` lines of `200 <connects>` and returns the connections opened.
fn check_write_out(text: &str, n: usize) -> Result<u64, String> {
    let mut transfers = 0;
    let mut connects = 0;
    for line in text.lines() {
        let parsed = line
            .split_once(' ')
            .and_then(|(status, new)| Some((status, new.parse::<u64>().ok()?)));
        match parsed {
            Some(("200", new)) => connects += new,
            _ => return Err(format!("curl: unexpected output `{line}`")),
        }
        transfers += 1;
    }
    if transfers != n {
        return Err(format!("curl made {transfers} requests, not {n}"));
    }
    Ok(connects)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn config_lists_the_url_n_times() {
        let text = config_text("http://127.0.0.1:8787/echo", 3);
        assert_eq!(text.lines().count(), 3);
        assert!(
            text.lines()
                .all(|line| line == r#"url = "http://127.0.0.1:8787/echo""#)
        );
    }

    #[test]
    fn write_out_counts_connections() {
        assert_eq!(check_write_out("200 1\n200 0\n200 0\n", 3), Ok(1));
        assert_eq!(check_write_out("200 1\n200 1\n", 2), Ok(2));
    }

    #[test]
    fn write_out_rejects_failures_and_short_runs() {
        assert!(check_write_out("200 1\n404 0\n", 2).is_err());
        assert!(check_write_out("200 1\n", 2).is_err());
        let err = check_write_out("curl: (7) Failed to connect\n", 1).unwrap_err();
        assert!(err.contains("Failed to connect"), "{err}");
    }
}
