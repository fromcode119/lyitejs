//! Translated programs: values from data must not crash the server or break out of the HTML.

use lyite::logic::{Host, Logic};
use serde_json::{json, Value};

/// A one-function program: `function f(x) { return <body>; }`.
fn program(ret: Value) -> Logic {
    let p = json!({
        "version": 1,
        "entries": { "f": "m#f@0" },
        "globals": { "m#f@0": { "fn": {
            "params": [{ "pat": { "k": "id", "n": "x" } }],
            "body": [{ "k": "ret", "v": ret }]
        } } }
    });
    Logic::from_json(&p.to_string()).unwrap()
}

fn run(ret: Value, x: Value) -> Result<String, String> {
    program(ret).render("f", &[x], &Host { env: json!({}), now: 0.0 })
}

fn global_call(name: &str) -> Value {
    json!({ "k": "call", "f": { "k": "global", "n": name }, "a": [{ "k": "var", "n": "x" }] })
}

fn method_call(name: &str, arg: Value) -> Value {
    json!({ "k": "call", "f": { "k": "get", "o": { "k": "var", "n": "x" }, "p": { "k": "lit", "v": name } }, "a": [arg] })
}

#[test]
fn percent_followed_by_a_multibyte_character_is_a_uri_error_not_a_crash() {
    let err = run(global_call("decodeURIComponent"), json!("%é1")).unwrap_err();
    assert!(err.contains("URIError"), "{err}");
    let err = run(global_call("decodeURIComponent"), json!("abc%")).unwrap_err();
    assert!(err.contains("URIError"), "{err}");
    assert_eq!(run(global_call("decodeURIComponent"), json!("a%20b%C3%A9")).unwrap(), "a b\u{e9}");
}

#[test]
fn url_search_params_with_a_broken_escape_keep_the_text() {
    let params = json!({ "k": "new", "f": { "k": "global", "n": "URLSearchParams" }, "a": [{ "k": "var", "n": "x" }] });
    let get = json!({ "k": "call", "f": { "k": "get", "o": params, "p": { "k": "lit", "v": "get" } }, "a": [{ "k": "lit", "v": "q" }] });
    assert_eq!(run(get, json!("q=%é%4")).unwrap(), "%\u{e9}%4");
}

#[test]
fn a_tag_name_from_data_cannot_break_out_of_the_tag() {
    let el = json!({ "k": "el", "type": { "k": "var", "n": "x" }, "props": [], "children": [] });
    let err = run(el.clone(), json!("img src=x onerror=alert(1)")).unwrap_err();
    assert!(err.contains("Invalid tag"), "{err}");
    assert_eq!(run(el, json!("my-el")).unwrap(), "<my-el></my-el>");
}

#[test]
fn huge_strings_and_arrays_are_refused() {
    let err = run(method_call("repeat", json!({ "k": "lit", "v": 1e12 })), json!("ab")).unwrap_err();
    assert!(err.contains("RangeError"), "{err}");
    let err = run(method_call("padStart", json!({ "k": "lit", "v": 1e12 })), json!("ab")).unwrap_err();
    assert!(err.contains("RangeError"), "{err}");
    let new_array = json!({ "k": "new", "f": { "k": "global", "n": "Array" }, "a": [{ "k": "var", "n": "x" }] });
    assert!(run(new_array.clone(), json!(4e9)).is_err());
    assert!(run(new_array, json!(-1)).unwrap_err().contains("RangeError"));
    let set_length = json!({ "k": "assign", "op": "=", "t": { "k": "get", "o": { "k": "var", "n": "x" }, "p": { "k": "lit", "v": "length" } }, "v": { "k": "lit", "v": 4e9 } });
    assert!(run(set_length, json!([])).is_err());
    let substr = method_call("substr", json!({ "k": "lit", "v": 1 }));
    let substr = json!({ "k": "call", "f": substr["f"], "a": [{ "k": "lit", "v": 1 }, { "k": "lit", "v": 1.8e19 }] });
    assert_eq!(run(substr, json!("abc")).unwrap(), "bc");
}

#[test]
fn regular_expressions_built_from_data_are_bounded() {
    let new_re = json!({ "k": "new", "f": { "k": "global", "n": "RegExp" }, "a": [{ "k": "var", "n": "x" }] });
    let err = run(new_re, json!("(a{1000}){1000}")).unwrap_err();
    assert!(err.contains("not translatable yet"), "{err}");
}

#[test]
fn one_render_cannot_build_a_huge_string() {
    // 40 MB is legal JavaScript, but past what a server render may build.
    let err = run(method_call("repeat", json!({ "k": "lit", "v": 20e6 })), json!("ab")).unwrap_err();
    assert!(err.contains("not translatable yet") && err.contains("MB"), "{err}");
    let doubled = json!({ "k": "bin", "op": "+", "a": { "k": "var", "n": "x" }, "b": { "k": "var", "n": "x" } });
    assert!(run(doubled, json!("a".repeat(20 << 20))).unwrap_err().contains("MB"));
    assert_eq!(run(method_call("repeat", json!({ "k": "lit", "v": 3 })), json!("ab")).unwrap(), "ababab");
}
