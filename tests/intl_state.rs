//! The resolved state of an `Intl` object is out of reach of script: a property written on an instance changes
//! nothing, and a plain object dressed up with one is an incompatible receiver, a TypeError, never a crash.

use lyite::logic::{Host, Logic};
use serde_json::{json, Value};

fn x(i: usize) -> Value {
    json!({ "k": "get", "o": { "k": "var", "n": "x" }, "p": { "k": "lit", "v": i } })
}

fn get(o: Value, p: Value) -> Value {
    json!({ "k": "get", "o": o, "p": p })
}

fn lit(v: &str) -> Value {
    json!({ "k": "lit", "v": v })
}

fn call(f: Value, a: Vec<Value>) -> Value {
    json!({ "k": "call", "f": f, "a": a })
}

fn assign(t: Value, v: Value) -> Value {
    json!({ "k": "assign", "op": "=", "t": t, "v": v })
}

/// `function f(x) { return <ret>; }`, called with `x`.
fn run(ret: Value, args: Value) -> Result<String, String> {
    let p = json!({
        "version": 1,
        "entries": { "f": "m#f@0" },
        "globals": { "m#f@0": { "fn": {
            "params": [{ "pat": { "k": "id", "n": "x" } }],
            "body": [{ "k": "ret", "v": { "k": "call", "f": { "k": "global", "n": "String" }, "a": [ret] } }]
        } } }
    });
    let host = Host {
        env: json!({}),
        now: 0.0,
    };
    Logic::from_json(&p.to_string()).unwrap().render("f", &[args], &host)
}

/// x = [constructor, [locales, options], method, [arg0, arg1], key, value].
fn constructor() -> Value {
    get(json!({ "k": "global", "n": "Intl" }), x(0))
}

/// `(x[6] = new Intl[x[0]](x[1][0], x[1][1]), x[6][x[4]] = x[5], x[6][x[2]](x[3][0], x[3][1]))`.
fn overwritten() -> Value {
    let made = json!({ "k": "new", "f": constructor(), "a": [get(x(1), json!({"k":"lit","v":0})), get(x(1), json!({"k":"lit","v":1}))] });
    json!({ "k": "seq", "items": [
        assign(x(6), made),
        assign(get(x(6), x(4)), x(5)),
        call(get(x(6), x(2)), vec![get(x(3), json!({"k":"lit","v":0})), get(x(3), json!({"k":"lit","v":1}))]),
    ] })
}

/// `Intl[x[0]].prototype[x[2]].call({ [x[4]]: x[5] }, x[3][0], x[3][1])`.
fn forged() -> Value {
    let method = get(get(constructor(), lit("prototype")), x(2));
    let fake = json!({ "k": "obj", "props": [{ "k": "prop", "key": x(4), "v": x(5) }] });
    call(
        get(method, lit("call")),
        vec![
            fake,
            get(x(3), json!({"k":"lit","v":0})),
            get(x(3), json!({"k":"lit","v":1})),
        ],
    )
}

#[test]
fn intl_state_cannot_be_read_forged_or_overwritten_from_script() {
    // Each service, a call, and state that would be out of range if it were ever decoded.
    let cases = [
        (
            "ListFormat",
            json!(["en", {}]),
            "format",
            json!([["a", "b"], null]),
            "@@lf",
            "en 99 99",
        ),
        (
            "RelativeTimeFormat",
            json!(["en", {}]),
            "format",
            json!([2, "day"]),
            "@@rtf",
            "en 999999999 true latn",
        ),
        (
            "PluralRules",
            json!(["en", {}]),
            "select",
            json!([1, null]),
            "@@pr",
            "en false 1 0 1000000000 1 21 Fraction halfExpand 1 false",
        ),
        (
            "NumberFormat",
            json!(["en", {}]),
            "formatToParts",
            json!([1.5, null]),
            "@@nf",
            "en Decimal - Symbol false 1 0 1000000000 1 21 Fraction false Auto Standard Auto halfExpand 1",
        ),
        (
            "DateTimeFormat",
            json!(["en", {"timeZone": "UTC"}]),
            "formatToParts",
            json!([0, null]),
            "@@dtf",
            "x",
        ),
        (
            "DisplayNames",
            json!(["en", {"type": "language"}]),
            "of",
            json!(["fr", null]),
            "@@fallback",
            "none",
        ),
        (
            "Collator",
            json!(["en", {}]),
            "resolvedOptions",
            json!([null, null]),
            "@@col",
            "en\t9\tdefault\troot\tstandard\t9\t-\t-\t9",
        ),
        (
            "Locale",
            json!(["en-US", null]),
            "toString",
            json!([null, null]),
            "@@tag",
            "zz-Zzzz",
        ),
    ];
    for (service, made, method, args, key, value) in cases {
        let plain = run(
            overwritten(),
            json!([service, made, method, args, "unrelated", 1, null]),
        );
        assert!(plain.is_ok(), "{service}: {plain:?}");
        let after = run(overwritten(), json!([service, made, method, args, key, value, null]));
        assert_eq!(after, plain, "{service}: a property named {key} changed the result");
        let fake = run(forged(), json!([service, made, method, args, key, value]));
        match fake {
            Err(e) if e.contains("TypeError") => {}
            other => panic!("{service}: an object with {key} was taken for an instance: {other:?}"),
        }
    }
}
