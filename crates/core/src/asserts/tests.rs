use std::time::Duration;

use serde_json::json;

use super::*;
use crate::http::Timings;
use crate::model::Sensitive;

/// An assert as its TOML block reads: the same keys and values.
fn assert(block: Value) -> Assert {
    serde_json::from_value(block.clone()).unwrap_or_else(|err| panic!("{block}: {err}"))
}

fn response() -> Response {
    let body = json!({
        "id": 7,
        "name": "Ada",
        "score": 9.5,
        "whole": 3.0,
        "big": 9_007_199_254_740_993_i64,
        "huge": u64::MAX,
        "tenth": 0.1,
        "admin": true,
        "deleted_at": null,
        "tags": ["a", 2, {"k": [1]}],
        "address": {"city": "London", "zip": 10},
        "users": [{"id": 1, "role": "x"}, {"id": 2, "role": "y"}],
    });
    Response {
        status: 201,
        headers: vec![
            (
                "content-type".into(),
                "application/json; charset=utf-8".into(),
            ),
            ("Vary".into(), "Accept".into()),
            ("vary".into(), "Origin".into()),
        ],
        body: body.to_string().into_bytes(),
        timings: Timings {
            first_byte: Duration::from_millis(10),
            total: Duration::from_micros(120_500),
        },
        ..Response::default()
    }
}

fn check_one(response: &Response, block: Value) -> TestResult {
    let request = PreparedRequest {
        asserts: vec![assert(block).into()],
        ..PreparedRequest::new("GET", "http://api.test/")
    };
    let mut results = check(&request, response);
    assert_eq!(results.len(), 1);
    results.remove(0)
}

/// Each assert with what its failure says, or `""` when it passes.
fn table(response: &Response, cases: &[(Value, &str)]) {
    for (block, want) in cases {
        let result = check_one(response, block.clone());
        let got = result.failure.map(|f| f.to_string()).unwrap_or_default();
        assert_eq!(&got, want, "{block}");
    }
}

#[test]
fn status() {
    table(
        &response(),
        &[
            (json!({"status": 201}), ""),
            (json!({"status": 200}), "expected 200, got 201"),
            (json!({"status": [200, 201]}), ""),
            (
                json!({"status": [200, 204]}),
                "expected one of 200, 204, got 201",
            ),
            (json!({"status": "2xx"}), ""),
            (json!({"status": "4xx"}), "expected 4xx, got 201"),
            (json!({"status": "200-201"}), ""),
            (json!({"status": "202-299"}), "expected 202-299, got 201"),
        ],
    );
}

#[test]
fn headers() {
    table(
        &response(),
        &[
            (json!({"header": "Content-Type", "exists": true}), ""),
            (
                json!({"header": "ETag", "exists": true}),
                "expected the header, got no header",
            ),
            (json!({"header": "ETag", "exists": false}), ""),
            (
                json!({"header": "VARY", "exists": false}),
                r#"expected no header, got "Accept", "Origin""#,
            ),
            // Any of its values.
            (json!({"header": "Vary", "equals": "Origin"}), ""),
            (
                json!({"header": "Vary", "equals": "origin"}),
                r#"expected "origin", got "Accept", "Origin""#,
            ),
            (json!({"header": "CONTENT-TYPE", "contains": "json"}), ""),
            (
                json!({"header": "Content-Type", "contains": "xml"}),
                r#"expected a value that contains "xml", got "application/json; charset=utf-8""#,
            ),
            (
                json!({"header": "ETag", "contains": ""}),
                r#"expected a value that contains "", got no header"#,
            ),
        ],
    );
}

#[test]
fn json_exists_counts_nodes() {
    table(
        &response(),
        &[
            (json!({"jsonpath": "$.id", "exists": true}), ""),
            (json!({"jsonpath": "$.deleted_at", "exists": true}), ""),
            (json!({"jsonpath": "$.users[*].id", "exists": true}), ""),
            (
                json!({"jsonpath": "$.nope", "exists": true}),
                "expected at least one node, got no node",
            ),
            (json!({"jsonpath": "$.nope", "exists": false}), ""),
            (
                json!({"jsonpath": "$.id", "exists": false}),
                "expected no node, got 1 node",
            ),
            (
                json!({"jsonpath": "$.users[*]", "exists": false}),
                "expected no node, got 2 nodes",
            ),
        ],
    );
}

#[test]
fn other_json_checks_need_one_node() {
    for (key, value, expected) in [
        ("equals", json!(1), "1"),
        ("not_equals", json!(99), "anything but 99"),
        ("contains", json!(1), "a string or array that contains 1"),
        ("gt", json!(0), "> 0"),
        ("type", json!("number"), "a number"),
    ] {
        table(
            &response(),
            &[
                (
                    json!({"jsonpath": "$.users[*].id", key: value}),
                    &format!("expected {expected}, got 2 nodes (the path must select exactly one)"),
                ),
                (
                    json!({"jsonpath": "$.nope", key: value}),
                    &format!("expected {expected}, got no node"),
                ),
            ],
        );
    }
    // A filter that selects one.
    table(
        &response(),
        &[
            (
                json!({"jsonpath": "$.users[?@.id == 2].role", "equals": "y"}),
                "",
            ),
            (
                json!({"jsonpath": "$.users[?match(@.role, '[w-x]')].id", "equals": 1}),
                "",
            ),
        ],
    );
}

#[test]
fn json_equality() {
    let pass = |path: &str, value: Value| {
        let response = response();
        table(
            &response,
            &[(json!({"jsonpath": path, "equals": value}), "")],
        );
        let result = check_one(&response, json!({"jsonpath": path, "not_equals": value}));
        assert!(!result.passed(), "{path} {value}");
    };
    pass("$.id", json!(7));
    pass("$.id", json!(7.0));
    pass("$.whole", json!(3));
    pass("$.tenth", json!(0.1));
    pass("$.big", json!(9_007_199_254_740_993_i64));
    pass("$.name", json!("Ada"));
    pass("$.admin", json!(true));
    pass("$.tags", json!(["a", 2.0, {"k": [1]}]));
    pass("$.address", json!({"zip": 10, "city": "London"}));

    let fail = |path: &str, value: Value, actual: &str| {
        let want = format!("expected {value}, got {actual}");
        table(
            &response(),
            &[
                (json!({"jsonpath": path, "equals": value}), &want),
                (json!({"jsonpath": path, "not_equals": value}), ""),
            ],
        );
    };
    fail("$.id", json!("7"), "7");
    fail("$.id", json!(7.5), "7");
    // One apart, and the same float.
    fail("$.big", json!(9_007_199_254_740_992.0), "9007199254740993");
    fail("$.huge", json!(i64::MAX), "18446744073709551615");
    fail("$.name", json!("ada"), r#""Ada""#);
    fail("$.admin", json!(1), "true");
    fail("$.deleted_at", json!(""), "null");
    fail("$.tags", json!(["a", 2]), r#"["a",2,{"k":[1]}]"#);
    fail("$.address.city", json!(["London"]), r#""London""#);
    let address = response();
    for partial in [
        json!({"city": "London"}),
        json!({"city": "London", "x": 10}),
    ] {
        let result = check_one(
            &address,
            json!({"jsonpath": "$.address", "equals": partial}),
        );
        assert!(!result.passed());
    }
}

#[test]
fn json_contains() {
    table(
        &response(),
        &[
            (json!({"jsonpath": "$.name", "contains": "da"}), ""),
            (json!({"jsonpath": "$.tags", "contains": 2}), ""),
            (json!({"jsonpath": "$.tags", "contains": {"k": [1]}}), ""),
            (
                json!({"jsonpath": "$.name", "contains": "DA"}),
                r#"expected a string or array that contains "DA", got "Ada""#,
            ),
            // An element, not a part of one.
            (
                json!({"jsonpath": "$.tags", "contains": ""}),
                r#"expected a string or array that contains "", got ["a",2,{"k":[1]}]"#,
            ),
            (
                json!({"jsonpath": "$.id", "contains": 7}),
                "expected a string or array that contains 7, got 7",
            ),
        ],
    );
}

#[test]
fn json_order() {
    table(
        &response(),
        &[
            (json!({"jsonpath": "$.id", "gt": 6.9}), ""),
            (json!({"jsonpath": "$.id", "gt": 7}), "expected > 7, got 7"),
            (json!({"jsonpath": "$.id", "ge": 7}), ""),
            (json!({"jsonpath": "$.id", "ge": 8}), "expected >= 8, got 7"),
            (json!({"jsonpath": "$.score", "lt": 10}), ""),
            (
                json!({"jsonpath": "$.score", "lt": 9.5}),
                "expected < 9.5, got 9.5",
            ),
            (json!({"jsonpath": "$.score", "le": 9.5}), ""),
            (
                json!({"jsonpath": "$.score", "le": 9}),
                "expected <= 9, got 9.5",
            ),
            (
                json!({"jsonpath": "$.big", "gt": 9_007_199_254_740_992.0}),
                "",
            ),
            (
                json!({"jsonpath": "$.name", "gt": 0}),
                r#"expected > 0, got "Ada""#,
            ),
            (
                json!({"jsonpath": "$.deleted_at", "le": 0}),
                "expected <= 0, got null",
            ),
        ],
    );
}

#[test]
fn json_types() {
    let all = [
        "string", "number", "integer", "boolean", "array", "object", "null",
    ];
    let cases: [(&str, &[&str]); 9] = [
        ("$.name", &["string"]),
        ("$.id", &["number", "integer"]),
        ("$.whole", &["number", "integer"]),
        ("$.huge", &["number", "integer"]),
        ("$.score", &["number"]),
        ("$.admin", &["boolean"]),
        ("$.tags", &["array"]),
        ("$.address", &["object"]),
        ("$.deleted_at", &["null"]),
    ];
    for (path, types) in cases {
        for kind in all {
            let result = check_one(&response(), json!({"jsonpath": path, "type": kind}));
            assert_eq!(result.passed(), types.contains(&kind), "{path} {kind}");
        }
    }
    table(
        &response(),
        &[(
            json!({"jsonpath": "$.score", "type": "integer"}),
            "expected an integer, got 9.5",
        )],
    );
}

#[test]
fn numbers_compare_by_value() {
    use Ordering::{Equal, Greater, Less};
    let cases = [
        ("1", Number::Float(1.5), Some(Less)),
        ("-1", Number::Float(-1.5), Some(Greater)),
        ("0", Number::Float(-0.5), Some(Greater)),
        ("0", Number::Float(-0.0), Some(Equal)),
        ("-0.0", Number::Integer(0), Some(Equal)),
        ("1.5", Number::Integer(1), Some(Greater)),
        ("-1.5", Number::Integer(-1), Some(Less)),
        ("1e300", Number::Integer(i64::MAX), Some(Greater)),
        ("5", Number::Float(f64::INFINITY), Some(Less)),
        ("5", Number::Float(f64::NEG_INFINITY), Some(Greater)),
        ("5", Number::Float(f64::NAN), None),
        ("5.5", Number::Float(f64::NAN), None),
    ];
    for (actual, want, order) in cases {
        let actual: serde_json::Number = serde_json::from_str(actual).unwrap();
        assert_eq!(compare(&actual, want), order, "{actual} {want:?}");
    }
}

/// A float in the response is the same float a TOML file gives: serde_json
/// needs `float_roundtrip` for that.
#[test]
fn floats_parse_exactly() {
    let mut seed = 0x9E37_79B9_7F4A_7C15_u64;
    for _ in 0..10_000 {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        let float = f64::from_bits(seed);
        if !float.is_finite() {
            continue;
        }
        let text = format!("{float:e}");
        let parsed: f64 = serde_json::from_str(&text).unwrap();
        assert_eq!(parsed.to_bits(), float.to_bits(), "{text}");
    }
}

#[test]
fn duration() {
    table(
        &response(),
        &[
            (json!({"max_duration_ms": 121}), ""),
            (
                json!({"max_duration_ms": 120}),
                "expected at most 120 ms, got 120.500 ms",
            ),
        ],
    );
}

#[test]
fn results_are_named_after_their_assert_in_order() {
    let cases = [
        (json!({"status": 200}), "status is 200"),
        (json!({"status": [200, 201]}), "status is one of 200, 201"),
        (json!({"status": "2xx"}), "status is 2xx"),
        (
            json!({"header": "ETag", "exists": false}),
            "header ETag does not exist",
        ),
        (
            json!({"header": "Vary", "equals": "a"}),
            r#"header Vary equals "a""#,
        ),
        (
            json!({"jsonpath": "$.a", "exists": true}),
            "jsonpath $.a exists",
        ),
        (
            json!({"jsonpath": "$.a", "equals": {"b": [1, 1.0, "x", true]}}),
            r#"jsonpath $.a equals {"b":[1,1.0,"x",true]}"#,
        ),
        (
            json!({"jsonpath": "$.a", "not_equals": 1}),
            "jsonpath $.a does not equal 1",
        ),
        (json!({"jsonpath": "$.a", "ge": 1}), "jsonpath $.a is >= 1"),
        (
            json!({"jsonpath": "$.a", "type": "integer"}),
            "jsonpath $.a is an integer",
        ),
        (json!({"max_duration_ms": 5}), "duration is at most 5 ms"),
    ];
    let request = PreparedRequest {
        asserts: cases
            .iter()
            .map(|(a, _)| assert(a.clone()).into())
            .collect(),
        ..PreparedRequest::new("GET", "http://api.test/")
    };
    let results = check(&request, &response());
    let names: Vec<&str> = results.iter().map(|r| r.name.as_str()).collect();
    assert_eq!(names, cases.map(|(_, name)| name));
    assert!(check(&PreparedRequest::default(), &response()).is_empty());
}

#[test]
fn a_body_that_is_not_json_is_an_error() {
    let path = || json!({"jsonpath": "$.id", "exists": false});
    let with = |body: &[u8]| Response {
        body: body.to_vec(),
        ..response()
    };
    let cases = [
        (with(b""), "the body is not JSON: it is empty"),
        (
            with(b"<html>"),
            "the body is not JSON: expected value at line 1 column 1",
        ),
        (
            with(b"{\"id\": 7} x"),
            "the body is not JSON: trailing characters at line 1 column 11",
        ),
        (
            with(&[b'['; 100_000]),
            "the body is not JSON: recursion limit exceeded at line 1 column 128",
        ),
        (
            Response {
                encoding: Some("zstd".into()),
                ..response()
            },
            "the body is not JSON: it is encoded as `zstd`, which Kerux does not decode",
        ),
        (
            Response {
                truncated: true,
                ..with(b"[1, 2")
            },
            "the body is too large to check: only its first 5 bytes were read",
        ),
    ];
    for (response, want) in cases {
        table(&response, &[(path(), want), (json!({"status": 201}), "")]);
    }
    // A byte order mark is skipped.
    table(
        &with(b"\xEF\xBB\xBF{\"id\": 7}"),
        &[(json!({"jsonpath": "$.id", "equals": 7}), "")],
    );
}

#[test]
fn a_bad_path_is_an_error() {
    for path in ["", "id", "$.", "$[", "$.id ", "$[?nope(@)]", "$.{{id}}"] {
        let result = check_one(&response(), json!({"jsonpath": path, "exists": false}));
        let Some(Failure::Error(why)) = result.failure else {
            panic!("{path}");
        };
        assert!(why.starts_with("invalid JSONPath: "), "{path}: {why}");
    }
}

#[test]
fn long_actual_values_are_cut() {
    let actual = |value: Value| {
        let response = Response {
            body: value.to_string().into_bytes(),
            ..response()
        };
        match check_one(&response, json!({"jsonpath": "$", "type": "null"})).failure {
            Some(Failure::Mismatch { actual, .. }) => actual,
            other => panic!("{other:?}"),
        }
    };
    // 198 characters and the quotes.
    for c in ["x", "é", "😀"] {
        assert_eq!(
            actual(json!(c.repeat(198))),
            format!("\"{}\"", c.repeat(198))
        );
        for len in [199, 5000, 1_000_000] {
            let want = format!("\"{}…", c.repeat(199));
            assert_eq!(actual(json!(c.repeat(len))), want);
        }
    }
    assert_eq!(actual(json!(vec![1; 100_000])).chars().count(), 201);

    let long = Response {
        headers: vec![("x".into(), "v".repeat(500))],
        ..response()
    };
    let result = check_one(&long, json!({"header": "x", "equals": ""}));
    let want = format!("expected \"\", got \"{}…", "v".repeat(199));
    assert_eq!(result.failure.unwrap().to_string(), want);
}

/// A server repeats what it was sent, and a failed assert goes to CI logs.
#[test]
fn results_hide_secrets() {
    let secret = "s3cr\"3t-value";
    let long = "L0ng".repeat(500);
    let mut request = PreparedRequest::new("GET", "http://api.test/");
    request.redaction.secrets = vec![Sensitive::new(secret), Sensitive::new(long.clone())];
    request.asserts = [
        json!({"header": "X-Echo", "equals": "no"}),
        json!({"header": "X-Echo", "contains": format!("no {secret}")}),
        json!({"header": "Set-Cookie", "equals": "no"}),
        json!({"jsonpath": "$", "equals": secret}),
        json!({"jsonpath": format!("$['{secret}']"), "exists": true}),
        json!({"jsonpath": secret, "exists": true}),
        // Cut after the secrets are hidden: never half of one.
        json!({"jsonpath": "$.cut", "type": "null"}),
        json!({"jsonpath": "$.long", "type": "null"}),
    ]
    .map(|block| assert(block).into())
    .to_vec();
    let response = Response {
        headers: vec![
            ("x-echo".into(), format!("got {secret}")),
            ("set-cookie".into(), "sid=n3w-session; Path=/".into()),
        ],
        body: json!({
            "a": secret,
            "cut": format!("{}{secret}", "x".repeat(195)),
            "long": format!("{}{long}", "x".repeat(20)),
        })
        .to_string()
        .into_bytes(),
        ..Response::default()
    };
    let results = check(&request, &response);
    for result in &results {
        let shown = format!("{result:?} {}", result.failure.as_ref().unwrap());
        for leak in ["s3cr", "3t-value", "L0ng", "n3w-session"] {
            assert!(!shown.contains(leak), "{shown}");
        }
    }
    let failures: Vec<String> = results
        .iter()
        .map(|r| r.failure.as_ref().unwrap().to_string())
        .collect();
    assert_eq!(failures[0], r#"expected "no", got "got ***""#);
    assert_eq!(failures[2], r#"expected "no", got "sid=***; Path=/""#);
    assert_eq!(
        failures[6],
        format!("expected null, got \"{}***\"", "x".repeat(195))
    );
    assert!(failures[7].starts_with(&format!("expected null, got \"{}***", "x".repeat(20))));
}
