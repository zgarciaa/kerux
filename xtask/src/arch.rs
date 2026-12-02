//! `cargo xtask arch-check`: the dependency rule of
//! [docs/ROADMAP.md](../../docs/ROADMAP.md#architecture-cargo-workspace).
//!
//! - `kerux-core`'s normal dependencies, direct or transitive, contain no
//!   `kerux-*` crate and no UI, HTTP, runtime, storage or script crate.
//! - Implementation crates (`http`, `script`, `storage`, `import`) depend on
//!   no `kerux-*` crate other than `kerux-core`.
//!
//! The graph comes from `cargo metadata` (all platforms, resolved features),
//! so a crate pulled in on one OS only is still caught. Only normal edges
//! count: dev-dependencies are free.

use std::collections::{HashMap, HashSet, VecDeque};
use std::fmt;
use std::path::Path;
use std::process::{Command, ExitCode};

use serde_json::Value;

const CORE: &str = "kerux-core";

const IMPLEMENTATION: &[&str] = &[
    "kerux-http",
    "kerux-script",
    "kerux-storage",
    "kerux-import",
];

/// Crates `kerux-core` must never reach through normal dependencies.
const BANNED_IN_CORE: &[&str] = &[
    "gpui",
    "gpui-component",
    "iced",
    "reqwest",
    "hyper",
    "tokio",
    "rusqlite",
    "keyring",
    "rquickjs",
    "boa_engine",
];

/// A forbidden dependency, with the chain of crates that leads to it.
#[derive(Debug, PartialEq, Eq)]
pub struct Violation {
    /// Package names from the offending workspace crate to the forbidden one.
    pub path: Vec<String>,
    pub rule: &'static str,
}

impl fmt::Display for Violation {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.path.join(" -> "), self.rule)
    }
}

const RULE_CORE: &str =
    "kerux-core must not depend on a kerux-* crate or a UI/implementation crate";
const RULE_IMPL: &str =
    "implementation crates may depend on kerux-core only, not on other kerux-* crates";

pub fn main() -> ExitCode {
    let metadata = match cargo_metadata() {
        Ok(metadata) => metadata,
        Err(err) => {
            eprintln!("arch-check: {err}");
            return ExitCode::FAILURE;
        }
    };
    match check(&metadata) {
        Ok(violations) if violations.is_empty() => {
            println!("arch-check: ok");
            ExitCode::SUCCESS
        }
        Ok(violations) => {
            for violation in &violations {
                eprintln!("arch-check: {violation}");
            }
            eprintln!("arch-check: {} violation(s)", violations.len());
            ExitCode::FAILURE
        }
        Err(err) => {
            eprintln!("arch-check: {err}");
            ExitCode::FAILURE
        }
    }
}

fn cargo_metadata() -> Result<Value, String> {
    let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".to_owned());
    let manifest = Path::new(env!("CARGO_MANIFEST_DIR")).join("../Cargo.toml");
    let output = Command::new(cargo)
        .args(["metadata", "--format-version", "1", "--manifest-path"])
        .arg(&manifest)
        .output()
        .map_err(|err| format!("could not run cargo metadata: {err}"))?;
    if !output.status.success() {
        return Err(format!(
            "cargo metadata failed:\n{}",
            String::from_utf8_lossy(&output.stderr)
        ));
    }
    serde_json::from_slice(&output.stdout).map_err(|err| format!("bad cargo metadata: {err}"))
}

/// The resolved graph restricted to normal edges, keyed by package id.
struct Graph<'a> {
    names: HashMap<&'a str, &'a str>,
    normal: HashMap<&'a str, Vec<&'a str>>,
    members: Vec<&'a str>,
}

impl<'a> Graph<'a> {
    fn parse(metadata: &'a Value) -> Result<Self, String> {
        let str_of = |value: &'a Value, what: &str| {
            value
                .as_str()
                .ok_or_else(|| format!("cargo metadata: missing {what}"))
        };
        let array_of = |value: &'a Value, what: &str| {
            value
                .as_array()
                .ok_or_else(|| format!("cargo metadata: missing {what}"))
        };

        let mut names = HashMap::new();
        for package in array_of(&metadata["packages"], "packages")? {
            names.insert(
                str_of(&package["id"], "package id")?,
                str_of(&package["name"], "package name")?,
            );
        }

        let members = array_of(&metadata["workspace_members"], "workspace_members")?
            .iter()
            .map(|id| str_of(id, "workspace member id"))
            .collect::<Result<_, _>>()?;

        let mut normal = HashMap::new();
        let nodes = array_of(
            &metadata["resolve"]["nodes"],
            "resolve.nodes (was --no-deps passed?)",
        )?;
        for node in nodes {
            let mut deps = Vec::new();
            for dep in array_of(&node["deps"], "node deps")? {
                // `kind` is null for a normal dependency, "dev" or "build" otherwise.
                let is_normal = array_of(&dep["dep_kinds"], "dep_kinds")?
                    .iter()
                    .any(|kind| kind["kind"].is_null());
                if is_normal {
                    deps.push(str_of(&dep["pkg"], "dep pkg")?);
                }
            }
            normal.insert(str_of(&node["id"], "node id")?, deps);
        }

        Ok(Self {
            names,
            normal,
            members,
        })
    }

    fn name(&self, id: &'a str) -> &'a str {
        self.names.get(id).copied().unwrap_or(id)
    }

    fn member(&self, name: &str) -> Option<&'a str> {
        self.members
            .iter()
            .copied()
            .find(|id| self.name(id) == name)
    }

    fn deps(&self, id: &str) -> &[&'a str] {
        self.normal.get(id).map_or(&[], Vec::as_slice)
    }
}

fn is_kerux(name: &str) -> bool {
    name.starts_with("kerux-")
}

/// Checks the rule on `cargo metadata --format-version 1` output (with the
/// resolve graph). `Err` means the metadata could not be read; violations are
/// returned in `Ok`.
pub fn check(metadata: &Value) -> Result<Vec<Violation>, String> {
    let graph = Graph::parse(metadata)?;
    let core = graph
        .member(CORE)
        .ok_or_else(|| format!("{CORE} is not a workspace member"))?;

    let mut violations = Vec::new();

    // Breadth-first from core, so each forbidden crate is reported through its
    // shortest chain. The walk stops at a forbidden crate: what it pulls in is
    // already covered by its own violation.
    let mut parent: HashMap<&str, &str> = HashMap::new();
    let mut seen = HashSet::from([core]);
    let mut queue = VecDeque::from([core]);
    while let Some(id) = queue.pop_front() {
        for &dep in graph.deps(id) {
            if !seen.insert(dep) {
                continue;
            }
            parent.insert(dep, id);
            let name = graph.name(dep);
            if is_kerux(name) || BANNED_IN_CORE.contains(&name) {
                let mut path = vec![name.to_owned()];
                let mut at = dep;
                while let Some(&up) = parent.get(at) {
                    path.push(graph.name(up).to_owned());
                    at = up;
                }
                path.reverse();
                violations.push(Violation {
                    path,
                    rule: RULE_CORE,
                });
            } else {
                queue.push_back(dep);
            }
        }
    }

    for &crate_name in IMPLEMENTATION {
        let Some(id) = graph.member(crate_name) else {
            continue;
        };
        for &dep in graph.deps(id) {
            let name = graph.name(dep);
            if is_kerux(name) && name != CORE {
                violations.push(Violation {
                    path: vec![crate_name.to_owned(), name.to_owned()],
                    rule: RULE_IMPL,
                });
            }
        }
    }

    Ok(violations)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const WORKSPACE: &[&str] = &[
        "kerux-core",
        "kerux-http",
        "kerux-script",
        "kerux-storage",
        "kerux-import",
        "kerux-cli",
        "kerux-gui",
        "xtask",
    ];

    /// The edges of the real workspace layout: binaries wire everything,
    /// implementation crates depend on core.
    const LAYOUT: &[(&str, &str)] = &[
        ("kerux-http", "kerux-core"),
        ("kerux-script", "kerux-core"),
        ("kerux-storage", "kerux-core"),
        ("kerux-import", "kerux-core"),
        ("kerux-cli", "kerux-core"),
        ("kerux-cli", "kerux-http"),
        ("kerux-cli", "kerux-storage"),
        ("kerux-gui", "kerux-core"),
        ("kerux-gui", "kerux-http"),
        ("kerux-gui", "gpui"),
        ("kerux-http", "reqwest"),
        ("reqwest", "hyper"),
        ("reqwest", "tokio"),
    ];

    fn id(name: &str) -> String {
        if WORKSPACE.contains(&name) {
            format!("path+file:///kerux/{name}#{name}@0.0.0")
        } else {
            format!("registry+https://github.com/rust-lang/crates.io-index#{name}@1.0.0")
        }
    }

    /// Minimal `cargo metadata` output: each edge is `(from, to, kind)`,
    /// with `kind` `None` for a normal dependency.
    fn metadata(edges: &[(&str, &str, Option<&str>)]) -> Value {
        let mut names: Vec<&str> = WORKSPACE.to_vec();
        for &(from, to, _) in edges {
            names.extend([from, to]);
        }
        names.sort_unstable();
        names.dedup();

        let packages: Vec<Value> = names
            .iter()
            .map(|name| json!({ "id": id(name), "name": name }))
            .collect();
        let nodes: Vec<Value> = names
            .iter()
            .map(|name| {
                let deps: Vec<Value> = edges
                    .iter()
                    .filter(|(from, _, _)| from == name)
                    .map(|(_, to, kind)| {
                        json!({
                            "name": to.replace('-', "_"),
                            "pkg": id(to),
                            "dep_kinds": [{ "kind": kind, "target": null }],
                        })
                    })
                    .collect();
                json!({ "id": id(name), "deps": deps })
            })
            .collect();
        let members: Vec<String> = WORKSPACE.iter().map(|name| id(name)).collect();

        json!({
            "packages": packages,
            "workspace_members": members,
            "resolve": { "nodes": nodes, "root": null },
        })
    }

    fn layout_plus(extra: &[(&'static str, &'static str, Option<&'static str>)]) -> Value {
        let mut edges: Vec<_> = LAYOUT.iter().map(|&(from, to)| (from, to, None)).collect();
        edges.extend_from_slice(extra);
        metadata(&edges)
    }

    fn reported(metadata: &Value) -> Vec<String> {
        check(metadata)
            .unwrap()
            .iter()
            .map(|violation| violation.path.join(" -> "))
            .collect()
    }

    #[test]
    fn the_layout_passes() {
        assert_eq!(reported(&layout_plus(&[])), Vec::<String>::new());
    }

    #[test]
    fn core_on_reqwest_fails_naming_the_edge() {
        let violations = check(&layout_plus(&[("kerux-core", "reqwest", None)])).unwrap();
        assert_eq!(violations.len(), 1);
        assert_eq!(violations[0].path, ["kerux-core", "reqwest"]);
        assert_eq!(violations[0].rule, RULE_CORE);
        assert!(
            violations[0]
                .to_string()
                .starts_with("kerux-core -> reqwest: ")
        );
    }

    #[test]
    fn core_on_gpui_fails_naming_the_edge() {
        assert_eq!(
            reported(&layout_plus(&[("kerux-core", "gpui", None)])),
            ["kerux-core -> gpui"]
        );
    }

    #[test]
    fn every_banned_crate_is_caught() {
        for &banned in BANNED_IN_CORE {
            let edges = [("kerux-core", banned, None)];
            assert_eq!(
                reported(&metadata(&edges)),
                [format!("kerux-core -> {banned}")]
            );
        }
    }

    #[test]
    fn a_transitive_dependency_is_reported_through_its_chain() {
        assert_eq!(
            reported(&layout_plus(&[
                ("kerux-core", "some-helper", None),
                ("some-helper", "tokio", None),
            ])),
            ["kerux-core -> some-helper -> tokio"]
        );
    }

    #[test]
    fn core_on_a_kerux_crate_fails() {
        assert_eq!(
            reported(&layout_plus(&[("kerux-core", "kerux-http", None)])),
            ["kerux-core -> kerux-http"]
        );
    }

    #[test]
    fn implementation_crates_must_not_depend_on_each_other() {
        assert_eq!(
            reported(&layout_plus(&[("kerux-storage", "kerux-import", None)])),
            ["kerux-storage -> kerux-import"]
        );
    }

    #[test]
    fn dev_dependencies_are_allowed() {
        assert_eq!(
            reported(&layout_plus(&[
                ("kerux-core", "tokio", Some("dev")),
                ("kerux-storage", "kerux-import", Some("dev")),
            ])),
            Vec::<String>::new()
        );
    }

    #[test]
    fn metadata_without_core_is_an_error() {
        let mut value = metadata(&[]);
        value["workspace_members"] = json!([id("kerux-http")]);
        assert!(check(&value).unwrap_err().contains("kerux-core"));
    }

    #[test]
    fn metadata_without_resolve_is_an_error() {
        let mut value = metadata(&[]);
        value["resolve"] = Value::Null;
        assert!(check(&value).unwrap_err().contains("--no-deps"));
    }
}
