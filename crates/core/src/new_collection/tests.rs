use super::*;
use crate::model::{ApiKeyLocation, Method, Part};

fn request(name: &str) -> Request {
    Request {
        name: name.into(),
        description: None,
        method: Method::try_from("GET".to_owned()).unwrap(),
        url: "http://127.0.0.1:8787/echo".into(),
        query: Vec::new(),
        headers: Vec::new(),
        variables: Variables::default(),
        auth: Auth::Inherit,
        body: None,
        scripts: Scripts::default(),
        asserts: Vec::new(),
    }
}

fn collection(variables: &[(&str, &str)], items: Vec<NewItem>) -> NewCollection {
    NewCollection {
        name: "Test".into(),
        description: None,
        variables: variables
            .iter()
            .map(|&(name, value)| (name, Variable::Value(value.into())))
            .collect(),
        auth: Auth::None,
        scripts: Scripts::default(),
        items,
        secret_names: BTreeSet::new(),
    }
}

fn bearer(token: &str) -> Auth {
    Auth::Bearer {
        token: Sensitive::new(token),
    }
}

fn with_auth(name: &str, auth: Auth) -> NewItem {
    NewItem::Request(Request {
        auth,
        ..request(name)
    })
}

fn at(new: &NewCollection, index: usize) -> &Request {
    match &new.items[index] {
        NewItem::Request(request) => request,
        NewItem::Folder(_) => panic!("a folder"),
    }
}

fn token(auth: &Auth) -> &str {
    match auth {
        Auth::Bearer { token } => token.expose(),
        auth => panic!("{auth:?}"),
    }
}

/// `name=value`, or `name` without a value.
fn secrets(moved: &MovedSecrets) -> Vec<String> {
    moved
        .values
        .iter()
        .map(|(name, value)| match value {
            Some(value) => format!("{name}={}", value.expose()),
            None => name.clone(),
        })
        .collect()
}

fn is_secret(new: &NewCollection, name: &str) -> bool {
    matches!(new.variables.get(name), Some(Variable::Secret(_)))
}

#[test]
fn auth_text_becomes_one_secret_per_value() {
    let basic = Auth::Basic {
        username: "ada".into(),
        password: Sensitive::new("pw"),
    };
    let key = Auth::ApiKey {
        name: "X-Api-Key".into(),
        value: Sensitive::new("k1"),
        location: ApiKeyLocation::Header,
    };
    let mut new = collection(
        &[],
        vec![
            with_auth("a", bearer("t1")),
            with_auth("b", bearer("t2")),
            with_auth("c", bearer("t1")),
            with_auth("d", basic),
            with_auth("e", key),
            with_auth("f", bearer("")),
        ],
    );
    let moved = new.move_secrets(PossibleSecrets::Keep);
    assert_eq!(
        secrets(&moved),
        ["password=pw", "token=t1", "token_2=t2", "x_api_key=k1"]
    );
    assert_eq!(token(&at(&new, 0).auth), "{{token}}");
    assert_eq!(token(&at(&new, 1).auth), "{{token_2}}");
    assert_eq!(token(&at(&new, 2).auth), "{{token}}");
    assert_eq!(token(&at(&new, 5).auth), "");
    for name in moved.values.keys() {
        assert!(is_secret(&new, name), "{name}");
    }
    // `***` in `Debug`.
    assert!(!format!("{moved:?}").contains("t1"));
}

#[test]
fn the_variables_of_a_credential_become_secrets() {
    // `token` uses `prefix`; `empty` and `elsewhere` have no value here.
    let mut new = collection(
        &[
            ("token", "{{prefix}}-abc"),
            ("prefix", r"p\{{x}}"),
            ("empty", ""),
            ("base_url", "http://127.0.0.1"),
        ],
        vec![
            with_auth("a", bearer("{{token}}")),
            with_auth("b", bearer("{{empty}}")),
            with_auth("c", bearer("{{elsewhere}}")),
        ],
    );
    assert!(new.possible_secrets().is_empty());
    let moved = new.move_secrets(PossibleSecrets::Keep);
    // A secret's value is not a template.
    assert_eq!(
        secrets(&moved),
        ["elsewhere", "empty", "prefix=p{{x}}", "token_2=-abc"]
    );
    assert_eq!(
        new.variables.get("token"),
        Some(&Variable::Value("{{prefix}}{{token_2}}".into()))
    );
    assert!(is_secret(&new, "prefix") && is_secret(&new, "elsewhere"));
    assert!(!is_secret(&new, "base_url"));
    assert!(new.undefined().is_empty());
}

#[test]
fn a_folder_variable_keeps_its_name_and_uses_a_secret() {
    let folder = NewFolder {
        file: FolderFile {
            name: Some("F".into()),
            variables: [("token", "inner")].into_iter().collect(),
            ..FolderFile::default()
        },
        items: vec![with_auth("a", bearer("{{token}}"))],
    };
    let mut new = collection(&[("token", "outer")], vec![NewItem::Folder(folder)]);
    let moved = new.move_secrets(PossibleSecrets::Keep);
    assert_eq!(secrets(&moved), ["token=outer", "token_2=inner"]);
    let NewItem::Folder(folder) = &new.items[0] else {
        panic!("a request");
    };
    assert_eq!(folder.file.variables.get("token"), Some("{{token_2}}"));
}

#[test]
fn an_authorization_header_keeps_its_scheme() {
    let headers = vec![
        Param::new("Authorization", "Bearer abc"),
        Param::new("authorization", "Bearer {{t}}"),
        Param::new("Proxy-Authorization", "Digest a=1"),
    ];
    let mut new = collection(
        &[],
        vec![NewItem::Request(Request {
            headers,
            ..request("a")
        })],
    );
    let moved = new.move_secrets(PossibleSecrets::Keep);
    assert_eq!(
        secrets(&moved),
        ["authorization=abc", "proxy_authorization=Digest a=1", "t"]
    );
    let values: Vec<&str> = at(&new, 0)
        .headers
        .iter()
        .map(|h| h.value.as_str())
        .collect();
    assert_eq!(
        values,
        [
            "Bearer {{authorization}}",
            "Bearer {{t}}",
            "{{proxy_authorization}}"
        ]
    );
}

fn doubtful() -> NewCollection {
    let part = Part {
        name: "client_secret".into(),
        content: PartContent::Text("cs".into()),
        content_type: None,
        enabled: true,
    };
    let items = vec![
        NewItem::Request(Request {
            headers: vec![
                Param::new("Cookie", "sid=1"),
                Param::new("Accept", "text/plain"),
                Param::new("X-Auth-Token", "{{plain}}"),
                Param::new("X-Session-Token", "{{elsewhere}}"),
            ],
            query: vec![
                Param::new("token_type", "bearer"),
                Param::new("api_key", "{{base_url}}/x"),
            ],
            body: Some(Body::Multipart { parts: vec![part] }),
            ..request("a")
        }),
        NewItem::Request(Request {
            body: Some(Body::Form {
                fields: vec![Param::new("password", "pw")],
            }),
            ..request("b")
        }),
    ];
    collection(
        &[
            ("apiKey", "k"),
            ("base_url", "http://127.0.0.1"),
            ("db", "postgres://ada:pw@host/x"),
            ("plain", "v"),
        ],
        items,
    )
}

#[test]
fn what_may_be_a_secret_is_for_the_user_to_say() {
    let places = [
        "collection: variable `apiKey`",
        "collection: variable `db`",
        "a: header `Cookie`",
        "a: part `client_secret`",
        "b: form field `password`",
        "variable `plain`",
    ];
    let mut new = doubtful();
    assert_eq!(new.possible_secrets(), places);
    let moved = new.move_secrets(PossibleSecrets::Keep);
    assert_eq!(moved, MovedSecrets::default());
    assert_eq!(new, doubtful());

    let moved = new.move_secrets(PossibleSecrets::Move);
    assert_eq!(
        secrets(&moved),
        [
            "apiKey=k",
            "client_secret=cs",
            "cookie=sid=1",
            "db=postgres://ada:pw@host/x",
            "password=pw",
            "plain=v"
        ]
    );
    assert_eq!(at(&new, 0).headers[0].value, "{{cookie}}");
    assert!(new.possible_secrets().is_empty());
    // Nothing is known about it.
    assert_eq!(new.undefined(), ["elsewhere".to_owned()].into());
}

#[test]
fn known_secrets_go_from_everywhere_they_can() {
    let mut new = collection(
        &[("link", "http://x/?t=tok-12345678")],
        vec![
            with_auth("a", bearer("tok-12345678")),
            NewItem::Request(Request {
                url: "http://x/tok-12345678".into(),
                description: Some("Use tok-12345678".into()),
                body: Some(Body::Json {
                    content: r#"{"t": "tok-12345678", "re": "\tok-12345678"}"#.into(),
                }),
                scripts: Scripts {
                    pre_request: None,
                    tests: Some("check('tok-12345678')".into()),
                },
                ..request("b")
            }),
            // Too common to look for.
            with_auth("c", bearer("password")),
            NewItem::Request(Request {
                url: "http://x/password".into(),
                ..request("d")
            }),
        ],
    );
    let moved = new.move_secrets(PossibleSecrets::Keep);
    assert_eq!(
        moved.as_text,
        [
            "b: the description, `token`",
            "b: the test script, `token`",
            // After a backslash.
            "b: a field, `token`"
        ]
    );
    assert!(!format!("{new:?}").contains("tok-12345678"));
    assert_eq!(at(&new, 1).url, "http://x/{{token}}");
    assert_eq!(
        new.variables.get("link"),
        Some(&Variable::Value("http://x/?t={{token}}".into()))
    );
    assert_eq!(at(&new, 3).url, "http://x/password");
}

#[test]
fn a_secret_inside_another_does_not_split_it() {
    let mut new = collection(
        &[("link", "http://x/abcd1234-and-more")],
        vec![
            with_auth("a", bearer("abcd1234")),
            with_auth("b", bearer("abcd1234-and-more")),
        ],
    );
    new.move_secrets(PossibleSecrets::Keep);
    assert_eq!(
        new.variables.get("link"),
        Some(&Variable::Value("http://x/{{token_2}}".into()))
    );
}

#[test]
fn secrets_never_share_an_environment_variable() {
    let key = |name: &str, value: &str| Auth::ApiKey {
        name: name.into(),
        value: Sensitive::new(value),
        location: ApiKeyLocation::Query,
    };
    let mut new = collection(
        &[("X.KEY", "plain")],
        vec![
            with_auth("a", key("x-key", "k1")),
            with_auth("b", key("2fa", "k2")),
            with_auth("c", key("ключ", "k3")),
        ],
    );
    let moved = new.move_secrets(PossibleSecrets::Keep);
    assert_eq!(secrets(&moved), ["_2fa=k2", "secret=k3", "x_key_2=k1"]);
}
