//! The criteria of Phase 1 milestone 4: precedence, interpolation in every
//! field, nested variables and cycles, missing names, escapes and secrets.

use std::cell::Cell;
use std::collections::BTreeMap;

use super::*;
use crate::model::{
    ApiKeyLocation, Auth, Body, CollectionFile, Environment, EnvironmentEntry, Folder, FolderFile,
    Item, Method, Param, Part, PartContent, RequestEntry, Revision, SPEC_VERSION, Sensitive,
};

const ID: &str = "0b6f6a3e-5d2c-4f1e-9a7b-3c8d2e1f4a50";

fn plain<'v>(vars: impl IntoIterator<Item = (&'v str, &'v str)>) -> Variables {
    vars.into_iter().collect()
}

fn decls<'v>(vars: impl IntoIterator<Item = (&'v str, &'v str)>) -> VariableDecls {
    vars.into_iter()
        .map(|(name, value)| (name, Variable::Value(value.to_owned())))
        .collect()
}

fn request(url: &str, variables: Variables) -> Request {
    Request {
        name: "Request".into(),
        description: None,
        method: Method::try_from("GET".to_owned()).unwrap(),
        url: url.into(),
        query: Vec::new(),
        headers: Vec::new(),
        variables,
        auth: Auth::Inherit,
        body: None,
        scripts: Default::default(),
        asserts: Vec::new(),
    }
}

fn folder(dir_name: &str, variables: Variables, items: Vec<Item>) -> Item {
    Item::Folder(Folder {
        dir_name: dir_name.into(),
        file: FolderFile {
            variables,
            ..FolderFile::default()
        },
        revision: None,
        items,
    })
}

fn entry(file_name: &str, request: Request) -> Item {
    Item::Request(RequestEntry {
        file_name: file_name.into(),
        request,
        revision: Revision::of(b""),
    })
}

/// A collection with `request` at `outer/inner/r.toml`, and two
/// environments.
fn collection(
    collection: VariableDecls,
    environment: VariableDecls,
    outer: Variables,
    inner: Variables,
    request: Request,
) -> Collection {
    Collection {
        root: std::path::PathBuf::from("test"),
        file: CollectionFile {
            version: SPEC_VERSION,
            id: CollectionId::try_from(ID.to_owned()).unwrap(),
            name: "Test".into(),
            description: None,
            order: Vec::new(),
            variables: collection,
            auth: Auth::None,
            scripts: Default::default(),
        },
        revision: Revision::of(b""),
        items: vec![folder(
            "outer",
            outer,
            vec![folder("inner", inner, vec![entry("r.toml", request)])],
        )],
        environments: BTreeMap::from([
            (
                "ci".to_owned(),
                EnvironmentEntry {
                    file: Environment {
                        name: "CI".into(),
                        variables: environment,
                    },
                    revision: Revision::of(b""),
                },
            ),
            (
                "local".to_owned(),
                EnvironmentEntry {
                    file: Environment {
                        name: "Local".into(),
                        variables: VariableDecls::default(),
                    },
                    revision: Revision::of(b""),
                },
            ),
        ]),
        broken_environments: BTreeMap::new(),
        warnings: Vec::new(),
    }
}

const PATH: &str = "outer/inner/r.toml";

/// Variables as name-value pairs, for tables of cases.
type Pairs = &'static [(&'static str, &'static str)];

/// Resolves the request at [`PATH`] with environment `ci`.
fn resolve(
    collection: &Collection,
    cli: &Variables,
    secrets: &dyn SecretStore,
    on_unresolved: OnUnresolved,
) -> Result<ResolvedRequest, ResolveError> {
    let run = Scope::new(collection, Some("ci"), cli).unwrap();
    let (scope, request) = run.for_request(PATH).unwrap();
    resolve_request(&scope, request, secrets, on_unresolved)
}

/// The URL of a request whose URL is `url`, with `vars` in the request.
fn url_of(url: &str, vars: Variables) -> Result<String, ResolveError> {
    let c = collection(
        VariableDecls::default(),
        VariableDecls::default(),
        Variables::default(),
        Variables::default(),
        request(url, vars),
    );
    resolve(&c, &Variables::default(), &NoSecrets, OnUnresolved::Error).map(|r| r.url.into_string())
}

/// Secrets from a map; counts lookups.
#[derive(Default)]
struct MapSecrets {
    values: BTreeMap<(Option<String>, String), String>,
    lookups: Cell<usize>,
}

impl MapSecrets {
    fn with(mut self, environment: Option<&str>, name: &str, value: &str) -> Self {
        self.values.insert(
            (environment.map(str::to_owned), name.to_owned()),
            value.to_owned(),
        );
        self
    }
}

impl SecretStore for MapSecrets {
    fn get(&self, key: &SecretKey<'_>, reference: &SecretRef) -> Result<Sensitive, SecretError> {
        assert_eq!(key.collection.as_str(), ID);
        self.lookups.set(self.lookups.get() + 1);
        self.values
            .get(&(key.environment.map(str::to_owned), key.name.to_owned()))
            .map(Sensitive::new)
            .ok_or_else(|| SecretError::missing(key, reference))
    }
}

#[test]
fn precedence_is_cli_request_folders_environment_collection() {
    // Every combination of the six places that can define `v`: the highest
    // one that does wins.
    let places = [
        "cli",
        "request",
        "inner",
        "outer",
        "environment",
        "collection",
    ];
    for mask in 1u32..(1 << places.len()) {
        let defines = |place: &str| {
            let i = places.iter().position(|p| *p == place).unwrap();
            mask & (1 << i) != 0
        };
        let vars = |place: &'static str| {
            if defines(place) {
                plain([("v", place)])
            } else {
                Variables::default()
            }
        };
        let declared = |place: &'static str| {
            if defines(place) {
                decls([("v", place)])
            } else {
                VariableDecls::default()
            }
        };
        let c = collection(
            declared("collection"),
            declared("environment"),
            vars("outer"),
            vars("inner"),
            request("{{v}}", vars("request")),
        );
        let resolved = resolve(&c, &vars("cli"), &NoSecrets, OnUnresolved::Error).unwrap();
        let winner = places.iter().find(|p| defines(p)).unwrap();
        assert_eq!(resolved.url.as_str(), *winner, "mask {mask:06b}");
    }
}

#[test]
fn scopes_list_their_sources_and_bindings() {
    let c = collection(
        decls([("base_url", "http://c")]),
        decls([("base_url", "http://e")]),
        plain([("x", "outer")]),
        Variables::default(),
        request("{{base_url}}", Variables::default()),
    );
    let cli = Variables::default();
    let run = Scope::new(&c, Some("ci"), &cli).unwrap();
    assert_eq!(
        run.sources().collect::<Vec<_>>(),
        [
            &Source::Cli,
            &Source::Environment("ci".into()),
            &Source::Collection
        ]
    );
    let (scope, _) = run.for_request(PATH).unwrap();
    assert_eq!(
        scope.sources().map(ToString::to_string).collect::<Vec<_>>(),
        [
            "--var",
            "the request",
            "folder `outer/inner/`",
            "folder `outer/`",
            "environment `ci`",
            "the collection"
        ]
    );
    assert_eq!(
        scope.get("base_url"),
        Some((
            &Source::Environment("ci".into()),
            Binding::Value("http://e")
        ))
    );
    assert_eq!(
        scope.get("x"),
        Some((&Source::Folder("outer/".into()), Binding::Value("outer")))
    );
    assert_eq!(scope.get("nope"), None);
    assert!(run.for_request("outer/nope.toml").is_none());

    // No environment: the collection's value.
    let run = Scope::new(&c, None, &cli).unwrap();
    assert_eq!(
        run.get("base_url"),
        Some((&Source::Collection, Binding::Value("http://c")))
    );
    assert_eq!(run.environment(), None);
}

#[test]
fn a_secret_given_on_the_command_line_stays_secret() {
    let secret = || Variable::Secret(SecretRef::default());
    let c = collection(
        VariableDecls::from_iter([("key", secret())]),
        VariableDecls::from_iter([("token", secret())]),
        Variables::default(),
        Variables::default(),
        request("http://x/{{key}}/{{token}}/{{page}}", Variables::default()),
    );
    let cli = plain([("key", "k-{{page}}"), ("token", "t0k3n"), ("page", "2")]);
    // The store is never asked.
    let resolved = resolve(&c, &cli, &NoSecrets, OnUnresolved::Error).unwrap();
    assert_eq!(resolved.url.as_str(), "http://x/k-2/t0k3n/2");
    assert_eq!(resolved.url.shown(), "http://x/***/***/2");
    let secrets: Vec<&str> = resolved.url.secrets().iter().map(|s| s.expose()).collect();
    assert_eq!(secrets, ["k-2", "t0k3n"]);
}

#[test]
fn an_unknown_environment_lists_the_known_ones() {
    let c = collection(
        VariableDecls::default(),
        VariableDecls::default(),
        Variables::default(),
        Variables::default(),
        request("x", Variables::default()),
    );
    let cli = Variables::default();
    let err = Scope::new(&c, Some("prod"), &cli).unwrap_err();
    assert_eq!(
        err.to_string(),
        "the collection has no environment `prod` (it has: ci, local)"
    );
}

#[test]
fn every_field_that_is_sent_is_resolved() {
    let vars = plain([("v", "1")]);
    let mut r = request("http://h/{{v}}", Variables::default());
    r.query = vec![
        Param::new("q{{v}}", "{{v}}"),
        Param {
            enabled: false,
            ..Param::new("off", "{{missing}}")
        },
    ];
    r.headers = vec![Param::new("X-{{v}}", "h{{v}}")];
    r.auth = Auth::ApiKey {
        name: "k{{v}}".into(),
        value: Sensitive::new("key{{v}}"),
        location: ApiKeyLocation::Query,
    };
    let bodies = [
        (
            Body::Json {
                content: r#"{"v": {{v}}}"#.into(),
            },
            ResolvedBody::Json(Text::plain(r#"{"v": 1}"#)),
        ),
        (
            Body::Xml {
                content: "<v>{{v}}</v>".into(),
            },
            ResolvedBody::Xml(Text::plain("<v>1</v>")),
        ),
        (
            Body::Text {
                content: "v={{v}}".into(),
                content_type: Some("text/{{v}}".into()),
            },
            ResolvedBody::Text {
                content: Text::plain("v=1"),
                content_type: Some(Text::plain("text/1")),
            },
        ),
        (
            Body::Form {
                fields: vec![
                    Param::new("f{{v}}", "{{v}}"),
                    Param {
                        enabled: false,
                        ..Param::new("off", "{{missing}}")
                    },
                ],
            },
            ResolvedBody::Form(vec![(Text::plain("f1"), Text::plain("1"))]),
        ),
        (
            Body::Multipart {
                parts: vec![
                    Part {
                        name: "p{{v}}".into(),
                        content: PartContent::Text("{{v}}".into()),
                        content_type: Some("text/{{v}}".into()),
                        enabled: true,
                    },
                    Part {
                        name: "file".into(),
                        content: PartContent::File("files/{{v}}.csv".into()),
                        content_type: None,
                        enabled: true,
                    },
                    Part {
                        name: "off".into(),
                        content: PartContent::Text("{{missing}}".into()),
                        content_type: None,
                        enabled: false,
                    },
                ],
            },
            ResolvedBody::Multipart(vec![
                ResolvedPart {
                    name: Text::plain("p1"),
                    content: ResolvedPartContent::Text(Text::plain("1")),
                    content_type: Some(Text::plain("text/1")),
                },
                ResolvedPart {
                    name: Text::plain("file"),
                    content: ResolvedPartContent::File(Text::plain("files/1.csv")),
                    content_type: None,
                },
            ]),
        ),
        (
            Body::File {
                path: "files/{{v}}.bin".into(),
                content_type: Some("application/{{v}}".into()),
            },
            ResolvedBody::File {
                path: Text::plain("files/1.bin"),
                content_type: Some(Text::plain("application/1")),
            },
        ),
    ];
    for (body, expected) in bodies {
        r.body = Some(body);
        let c = collection(
            VariableDecls::default(),
            VariableDecls::default(),
            Variables::default(),
            Variables::default(),
            r.clone(),
        );
        let resolved = resolve(&c, &vars, &NoSecrets, OnUnresolved::Error).unwrap();
        assert_eq!(resolved.url.as_str(), "http://h/1");
        assert_eq!(
            resolved.query,
            [(Text::plain("q1"), Text::plain("1"))],
            "disabled params are left out"
        );
        assert_eq!(resolved.headers, [(Text::plain("X-1"), Text::plain("h1"))]);
        assert_eq!(
            resolved.auth,
            ResolvedAuth::ApiKey {
                name: Text::plain("k1"),
                value: Text::secret("key1"),
                location: ApiKeyLocation::Query,
            }
        );
        assert_eq!(resolved.body, Some(expected));
    }
}

#[test]
fn auth_fields_are_resolved_and_credentials_are_secret() {
    let scope_vars = plain([("user", "ada"), ("pw", "hunter2"), ("tok", "t")]);
    let c = collection(
        VariableDecls::default(),
        VariableDecls::default(),
        Variables::default(),
        Variables::default(),
        request("x", Variables::default()),
    );
    let run = Scope::new(&c, None, &scope_vars).unwrap();
    let mut resolver = Resolver::new(&run, &NoSecrets, OnUnresolved::Error);
    let cases = [
        // The collection's auth: none.
        (Auth::Inherit, ResolvedAuth::None),
        (Auth::None, ResolvedAuth::None),
        (
            Auth::Bearer {
                token: Sensitive::new("{{tok}}"),
            },
            ResolvedAuth::Bearer {
                token: Text::secret("t"),
            },
        ),
        (
            Auth::Basic {
                username: "{{user}}".into(),
                password: Sensitive::new("{{pw}}"),
            },
            ResolvedAuth::Basic {
                username: Text::plain("ada"),
                password: Text::secret("hunter2"),
            },
        ),
    ];
    for (auth, expected) in cases {
        let resolved = resolver.auth(&auth).unwrap();
        assert_eq!(resolved, expected);
        assert!(!format!("{resolved:?}").contains("hunter2"));
    }
    resolver.finish().unwrap();
}

#[test]
fn variables_can_use_other_variables() {
    let cases: &[(Pairs, &str, &str)] = &[
        (
            &[("host", "h"), ("base", "http://{{host}}")],
            "{{base}}/x",
            "http://h/x",
        ),
        (
            &[("a", "{{b}}{{b}}"), ("b", "{{c}}-"), ("c", "z")],
            "{{a}}",
            "z-z-",
        ),
        // An escaped reference in a value stays literal; values are read
        // once, so the `{{b}}` it leaves is not read again.
        (&[("a", r"\{{b}}"), ("b", "nope")], "{{a}}", "{{b}}"),
        // Text that is not a variable in a value is kept.
        (&[("a", "{{ b }}")], "{{a}}", "{{ b }}"),
    ];
    for (vars, url, expected) in cases {
        assert_eq!(
            url_of(url, vars.iter().copied().collect()).unwrap(),
            *expected,
            "{vars:?}"
        );
    }
}

#[test]
fn deeply_nested_variables_resolve_without_blowing_up() {
    // Each variable uses the next twice: 2^60 copies without the cache.
    let names: Vec<String> = (0..60).map(|i| format!("v{i}")).collect();
    let mut vars: Vec<(String, String)> = names
        .windows(2)
        .map(|w| (w[0].clone(), format!("{{{{{0}}}}}{{{{{0}}}}}", w[1])))
        .collect();
    vars.push((names[59].clone(), String::new()));
    let vars: Variables = vars.into_iter().collect();
    assert_eq!(url_of("x{{v0}}x", vars).unwrap(), "xx");

    // A chain of MAX_DEPTH variables resolves; one more is an error.
    let chain = |n: usize| -> Variables {
        (0..n)
            .map(|i| {
                let value = if i + 1 == n {
                    "end".to_owned()
                } else {
                    format!("{{{{c{}}}}}", i + 1)
                };
                (format!("c{i}"), value)
            })
            .collect()
    };
    assert_eq!(url_of("{{c0}}", chain(MAX_DEPTH)).unwrap(), "end");
    let err = url_of("{{c0}}", chain(MAX_DEPTH + 1)).unwrap_err();
    assert_eq!(err, ResolveError::TooDeep("c0".into()));
    assert_eq!(
        err.to_string(),
        "variable `c0` uses variables nested more than 64 levels deep"
    );
    // Far deeper chains fail the same way instead of overflowing the stack.
    let err = url_of("{{c0}}", chain(100_000)).unwrap_err();
    assert_eq!(err, ResolveError::TooDeep("c0".into()));
}

#[test]
fn a_cycle_is_an_error_naming_it() {
    let cases: &[(Pairs, &str, &[&str])] = &[
        (&[("a", "{{a}}")], "{{a}}", &["a", "a"]),
        (
            &[("a", "x{{b}}"), ("b", "{{a}}")],
            "{{a}}",
            &["a", "b", "a"],
        ),
        (
            &[("a", "{{b}}"), ("b", "{{c}}"), ("c", "{{b}}")],
            "/{{a}}",
            &["b", "c", "b"],
        ),
    ];
    for (vars, url, cycle) in cases {
        let err = url_of(url, vars.iter().copied().collect()).unwrap_err();
        assert_eq!(
            err,
            ResolveError::Cycle(cycle.iter().map(|s| s.to_string()).collect())
        );
    }
    let err = url_of("{{a}}", plain([("a", "x{{b}}"), ("b", "{{a}}")])).unwrap_err();
    assert_eq!(
        err.to_string(),
        "variables use each other in a cycle: a → b → a"
    );
}

#[test]
fn missing_names_are_listed_with_where_they_are_used() {
    let mut r = request(
        "{{base_url}}/{{size}}",
        plain([("greeting", "hi {{user}}")]),
    );
    r.headers = vec![
        Param::new("X-Size", "{{size}}"),
        Param::new("X-Greeting", "{{greeting}}"),
    ];
    r.body = Some(Body::Json {
        content: "{{size}} {{user}}".into(),
    });
    r.auth = Auth::Bearer {
        token: Sensitive::new("{{token}}"),
    };
    let c = collection(
        decls([("base_url", "http://h")]),
        VariableDecls::default(),
        Variables::default(),
        Variables::default(),
        r,
    );
    let err = resolve(&c, &Variables::default(), &NoSecrets, OnUnresolved::Error).unwrap_err();
    assert_eq!(
        err,
        ResolveError::Unresolved(vec![
            Missing {
                name: "size".into(),
                used_in: vec![Field::Url, Field::Header("X-Size".into()), Field::Body],
            },
            Missing {
                name: "token".into(),
                used_in: vec![Field::Auth("token")],
            },
            Missing {
                name: "user".into(),
                used_in: vec![Field::Variable("greeting".into()), Field::Body],
            },
        ])
    );
    assert_eq!(
        err.to_string(),
        "unresolved variables: `size` in the URL, header `X-Size`, the body; \
         `token` in auth `token`; `user` in variable `greeting`, the body"
    );

    // --allow-unresolved: sent as written.
    let resolved = resolve(&c, &Variables::default(), &NoSecrets, OnUnresolved::Keep).unwrap();
    assert_eq!(resolved.url.as_str(), "http://h/{{size}}");
    assert_eq!(
        resolved.headers[1],
        (Text::plain("X-Greeting"), Text::plain("hi {{user}}"))
    );
    assert_eq!(
        resolved.auth,
        ResolvedAuth::Bearer {
            token: Text::secret("{{token}}")
        }
    );
}

#[test]
fn escapes_and_invalid_names_stay_literal() {
    let vars = || plain([("x", "1")]);
    let cases = [
        (r"\{{x}}", "{{x}}"),
        (r"a\{{x}}b{{x}}", "a{{x}}b1"),
        (r"\\{{x}}", r"\\1"),
        ("{{ x }}", "{{ x }}"),
        ("{{x}", "{{x}"),
        ("{{{x}}}", "{1}"),
        // Not a variable: no error even though no `9` is defined.
        ("{{9}}", "{{9}}"),
    ];
    for (url, expected) in cases {
        assert_eq!(url_of(url, vars()).unwrap(), expected, "{url:?}");
    }
}

#[test]
fn secrets_resolve_through_the_store_and_never_leak() {
    let mut r = request("{{base_url}}/{{path}}", Variables::default());
    r.headers = vec![
        Param::new("X-Key", "{{api_key}}"),
        Param::new("X-Key-Again", "{{api_key}}"),
        Param::new("X-Plain", "{{path}}"),
    ];
    r.auth = Auth::Bearer {
        token: Sensitive::new("{{api_token}}"),
    };
    let collection_vars: VariableDecls = [
        ("base_url", Variable::Value("http://h".into())),
        ("api_key", Variable::Secret(SecretRef::default())),
        // Shadowed by the environment's secret.
        ("api_token", Variable::Value("collection-default".into())),
    ]
    .into_iter()
    .collect();
    let env_vars: VariableDecls = [
        (
            "api_token",
            Variable::Secret(SecretRef {
                env: Some("CI_TOKEN".into()),
            }),
        ),
        ("path", Variable::Value("p".into())),
    ]
    .into_iter()
    .collect();
    let c = collection(
        collection_vars,
        env_vars,
        Variables::default(),
        Variables::default(),
        r,
    );
    let secrets = MapSecrets::default()
        .with(None, "api_key", "s3cr3t-key-{{path}}")
        .with(Some("ci"), "api_token", "s3cr3t-token");
    let resolved = resolve(&c, &Variables::default(), &secrets, OnUnresolved::Error).unwrap();
    // A secret's value is used as is: `{{path}}` in it is not resolved.
    assert_eq!(resolved.headers[0].1.as_str(), "s3cr3t-key-{{path}}");
    assert!(resolved.headers[0].1.is_secret());
    assert!(!resolved.headers[2].1.is_secret());
    assert_eq!(
        resolved.auth,
        ResolvedAuth::Bearer {
            token: Text::secret("s3cr3t-token")
        }
    );
    // Read once each, though `api_key` is used twice.
    assert_eq!(secrets.lookups.get(), 2);
    let shown = format!("{resolved:?} {resolved:#?}");
    assert!(!shown.contains("s3cr3t"), "{shown}");
    assert_eq!(format!("{}", resolved.headers[0].1), "***");

    // A secret inside another variable makes it secret too.
    let mut r = request("x", plain([("auth", "Key {{api_key}}")]));
    r.headers = vec![Param::new("Authorization", "{{auth}}")];
    let c2 = collection(
        [("api_key", Variable::Secret(SecretRef::default()))]
            .into_iter()
            .collect(),
        VariableDecls::default(),
        Variables::default(),
        Variables::default(),
        r,
    );
    let resolved = resolve(&c2, &Variables::default(), &secrets, OnUnresolved::Error).unwrap();
    assert!(resolved.headers[0].1.is_secret());

    // Errors name references and variables, never values: a missing secret,
    // and a missing variable next to a resolved secret.
    let only_key = MapSecrets::default().with(None, "api_key", "s3cr3t-key");
    let err = resolve(&c, &Variables::default(), &only_key, OnUnresolved::Error).unwrap_err();
    assert_eq!(
        err.to_string(),
        "secret `api_token` of environment `ci` has no value: it is not in the \
         keychain and the environment variable CI_TOKEN is not set"
    );
    let mut r = request("{{api_key}}{{nope}}", Variables::default());
    r.auth = Auth::Inherit;
    let c3 = collection(
        [("api_key", Variable::Secret(SecretRef::default()))]
            .into_iter()
            .collect(),
        VariableDecls::default(),
        Variables::default(),
        Variables::default(),
        r,
    );
    let err = resolve(&c3, &Variables::default(), &only_key, OnUnresolved::Error).unwrap_err();
    for shown in [err.to_string(), format!("{err:?}")] {
        assert!(!shown.contains("s3cr3t"), "{shown}");
        assert!(shown.contains("nope"), "{shown}");
    }
}

/// The two folders around [`PATH`], outer first.
fn folder_files(c: &mut Collection) -> (&mut FolderFile, &mut FolderFile) {
    let Item::Folder(outer) = &mut c.items[0] else {
        unreachable!()
    };
    let Item::Folder(inner) = &mut outer.items[0] else {
        unreachable!()
    };
    (&mut outer.file, &mut inner.file)
}

/// The request at [`PATH`].
fn request_at_path(c: &mut Collection) -> &mut Request {
    let Item::Folder(outer) = &mut c.items[0] else {
        unreachable!()
    };
    let Item::Folder(inner) = &mut outer.items[0] else {
        unreachable!()
    };
    let Item::Request(entry) = &mut inner.items[0] else {
        unreachable!()
    };
    &mut entry.request
}

fn bearer(token: &str) -> Auth {
    Auth::Bearer {
        token: Sensitive::new(token),
    }
}

#[test]
fn auth_is_inherited_from_the_nearest_folder_that_sets_one() {
    let mut c = collection(
        decls([("tok", "collection-token"), ("who", "collection")]),
        VariableDecls::default(),
        plain([("who", "outer")]),
        Variables::default(),
        request("x", plain([("who", "request")])),
    );
    c.file.auth = bearer("{{tok}}");
    let cli = Variables::default();
    let inherited = |c: &Collection| {
        let run = Scope::new(c, Some("ci"), &cli).unwrap();
        let (scope, _) = run.for_request(PATH).unwrap();
        let (source, auth) = scope.inherited_auth();
        (source.clone(), auth.clone())
    };
    let auth_of = |c: &Collection| {
        resolve(c, &cli, &NoSecrets, OnUnresolved::Error)
            .unwrap()
            .auth
    };

    // Every folder inherits: the collection's.
    assert_eq!(inherited(&c), (Source::Collection, bearer("{{tok}}")));
    assert_eq!(
        auth_of(&c),
        ResolvedAuth::Bearer {
            token: Text::secret("collection-token")
        }
    );

    // The outer folder sets one, the inner inherits: the outer's, with the
    // variables resolved in the request's scope.
    let basic = Auth::Basic {
        username: "{{who}}".into(),
        password: Sensitive::new("pw"),
    };
    folder_files(&mut c).0.auth = basic.clone();
    assert_eq!(inherited(&c), (Source::Folder("outer/".into()), basic));
    assert_eq!(
        auth_of(&c),
        ResolvedAuth::Basic {
            username: Text::plain("request"),
            password: Text::secret("pw"),
        }
    );

    // The inner folder's `none` stops inheritance.
    folder_files(&mut c).1.auth = Auth::None;
    assert_eq!(
        inherited(&c),
        (Source::Folder("outer/inner/".into()), Auth::None)
    );
    assert_eq!(auth_of(&c), ResolvedAuth::None);

    // A request's own auth is its own; `none` sends none.
    folder_files(&mut c).1.auth = Auth::Inherit;
    request_at_path(&mut c).auth = Auth::None;
    assert_eq!(auth_of(&c), ResolvedAuth::None);
    request_at_path(&mut c).auth = bearer("own");
    assert_eq!(
        auth_of(&c),
        ResolvedAuth::Bearer {
            token: Text::secret("own")
        }
    );

    // The run's scope (no request) inherits the collection's; a collection
    // set to `inherit` in memory means none.
    let run = Scope::new(&c, None, &cli).unwrap();
    assert_eq!(run.inherited_auth().1, &bearer("{{tok}}"));
    c.file.auth = Auth::Inherit;
    let run = Scope::new(&c, None, &cli).unwrap();
    assert_eq!(run.inherited_auth(), (&Source::Collection, &Auth::None));
}

#[test]
fn shown_text_hides_each_secret_part() {
    let c = collection(
        [
            ("api_key", Variable::Secret(SecretRef::default())),
            ("host", Variable::Value("h".into())),
        ]
        .into_iter()
        .collect(),
        VariableDecls::default(),
        plain([("auth", "Key {{api_key}}")]),
        Variables::default(),
        request("x", Variables::default()),
    );
    let cli = Variables::default();
    let secrets = MapSecrets::default().with(None, "api_key", "s3cr3t-key");
    let run = Scope::new(&c, None, &cli).unwrap();
    let (scope, _) = run.for_request(PATH).unwrap();
    let mut resolver = Resolver::new(&scope, &secrets, OnUnresolved::Keep);
    let text = |resolver: &mut Resolver<'_, '_>, template: &str| {
        let text = resolver.text(template, Field::Url).unwrap();
        (text.as_str().to_owned(), text.shown().to_owned())
    };
    let cases = [
        ("http://{{host}}/", "http://h/", "http://h/"),
        ("{{api_key}}", "s3cr3t-key", "***"),
        ("x={{auth}}&y", "x=Key s3cr3t-key&y", "x=Key ***&y"),
        (
            "{{api_key}}/{{host}}/{{nope}}",
            "s3cr3t-key/h/{{nope}}",
            "***/h/{{nope}}",
        ),
    ];
    for (template, value, shown) in cases {
        assert_eq!(
            text(&mut resolver, template),
            (value.to_owned(), shown.to_owned())
        );
    }
    // A credential field is hidden whole, even when written as a literal.
    let auth = resolver
        .auth(&Auth::Basic {
            username: "{{host}}".into(),
            password: Sensitive::new("literal-{{host}}"),
        })
        .unwrap();
    let ResolvedAuth::Basic { username, password } = auth else {
        unreachable!()
    };
    assert_eq!((username.shown(), password.shown()), ("h", "***"));
    assert_eq!(password.as_str(), "literal-h");
}

/// Every string of an assert (Q31), resolved with the rest of the request.
#[test]
fn asserts_are_resolved() {
    use crate::model::{Assert, StatusMatch};
    let assert = |block: serde_json::Value| -> Assert { serde_json::from_value(block).unwrap() };
    let mut r = request("http://h/", plain([("n", "Vary"), ("id", "7")]));
    r.asserts = [
        serde_json::json!({"status": 200}),
        serde_json::json!({"header": "{{n}}", "equals": "a {{id}}"}),
        serde_json::json!({"jsonpath": "$[?@.id == '{{id}}']", "exists": true}),
        // Values, not keys.
        serde_json::json!({"jsonpath": "$", "equals": {"{{id}}": ["{{id}}", 1, "\\{{id}}"]}}),
        serde_json::json!({"jsonpath": "$", "not_equals": "{{api_key}}"}),
    ]
    .map(assert)
    .to_vec();
    let mut c = collection(
        [("api_key", Variable::Secret(SecretRef::default()))]
            .into_iter()
            .collect(),
        VariableDecls::default(),
        Variables::default(),
        Variables::default(),
        r,
    );
    let secrets = MapSecrets::default().with(None, "api_key", "s3cr3t-key");
    let cli = Variables::default();
    let resolved = resolve(&c, &cli, &secrets, OnUnresolved::Error).unwrap();
    let got: Vec<&Assert> = resolved.asserts.iter().map(|a| a.assert()).collect();
    let want = [
        serde_json::json!({"status": 200}),
        serde_json::json!({"header": "Vary", "equals": "a 7"}),
        serde_json::json!({"jsonpath": "$[?@.id == '7']", "exists": true}),
        serde_json::json!({"jsonpath": "$", "equals": {"{{id}}": ["7", 1, "{{id}}"]}}),
        serde_json::json!({"jsonpath": "$", "not_equals": "s3cr3t-key"}),
    ]
    .map(assert);
    assert_eq!(got, want.iter().collect::<Vec<_>>());
    let shown = format!("{resolved:?}");
    assert!(!shown.contains("s3cr3t"), "{shown}");
    // The history and the results look for an assert's secrets too.
    let prepared = crate::prepare(resolved, std::path::Path::new(""), Default::default());
    assert_eq!(prepared.redaction.secrets, [Sensitive::new("s3cr3t-key")]);

    // A missing name stops the request, naming the assert.
    request_at_path(&mut c).asserts = vec![
        Assert::Status(StatusMatch::Code(200)),
        assert(serde_json::json!({"header": "{{nope}}", "contains": "{{nope}}"})),
    ];
    let err = resolve(&c, &cli, &secrets, OnUnresolved::Error).unwrap_err();
    assert_eq!(err.to_string(), "unresolved variable: `nope` in assert 2");
    assert!(resolve(&c, &cli, &secrets, OnUnresolved::Keep).is_ok());
}
