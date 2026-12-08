//! `String.prototype.localeCompare` against what Node 22 with ICU 78.3 answers (`fixtures/locale-compare.jsonl`),
//! and the text, locales and options it refuses rather than order differently.

use lyite::logic::{Host, Logic};
use serde_json::{json, Value};

fn x(i: usize) -> Value {
    json!({ "k": "get", "o": { "k": "var", "n": "x" }, "p": { "k": "lit", "v": i } })
}

/// `function f(x) { return String(x[0].localeCompare(x[1], x[2] ?? undefined, x[3] ?? undefined)); }`, called.
fn run(args: Value) -> Result<String, String> {
    let opt = |i| json!({ "k": "logic", "op": "??", "a": x(i), "b": { "k": "undef" } });
    let compare = json!({ "k": "call",
        "f": { "k": "get", "o": x(0), "p": { "k": "lit", "v": "localeCompare" } },
        "a": [x(1), opt(2), opt(3)] });
    let p = json!({
        "version": 1,
        "entries": { "f": "m#f@0" },
        "globals": { "m#f@0": { "fn": {
            "params": [{ "pat": { "k": "id", "n": "x" } }],
            "body": [{ "k": "ret", "v": { "k": "call", "f": { "k": "global", "n": "String" }, "a": [compare] } }]
        } } }
    });
    let host = Host {
        env: json!({}),
        now: 0.0,
    };
    Logic::from_json(&p.to_string()).unwrap().render("f", &[args], &host)
}

#[test]
fn locale_compare_orders_ascii_as_node_does() {
    let text = std::fs::read_to_string(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/locale-compare.jsonl"
    ))
    .unwrap();
    let (mut checked, mut wrong) = (0, Vec::new());
    for line in text.lines().skip(1) {
        let case: Value = serde_json::from_str(line).unwrap();
        let got = run(json!([case["a"], case["b"], case["l"], null]));
        let expected = case["r"].to_string();
        checked += 1;
        if got.as_deref() != Ok(expected.as_str()) {
            wrong.push(format!("{line}\n    lyite: {got:?}"));
        }
    }
    assert!(
        wrong.is_empty(),
        "{} of {checked} differ from Node:\n{}",
        wrong.len(),
        wrong.iter().take(20).cloned().collect::<Vec<_>>().join("\n")
    );
}

#[test]
fn locale_compare_refuses_what_it_would_order_differently() {
    for args in [
        json!(["a", "\u{e1}", null, null]),
        json!(["\u{430}", "b", null, null]),
        json!(["a", "b", "sv", null]),
        json!(["a", "b", "en-u-kf-upper", null]),
        json!(["a", "b", null, { "numeric": true }]),
    ] {
        match run(args.clone()) {
            Err(e) if e.contains("localeCompare") => {}
            other => panic!("{args}: {other:?}"),
        }
    }
}
