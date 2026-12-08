//! `Intl.Collator` and `String.prototype.localeCompare` against what Node 22 with ICU 78.3 and CLDR 48 answers
//! (`fixtures/intl-collator.jsonl`): every locale's tailorings, the options, and the locales they resolve to.

use lyite::logic::{Host, Logic};
use serde_json::{json, Value};

fn x(i: usize) -> Value {
    json!({ "k": "get", "o": { "k": "var", "n": "x" }, "p": { "k": "lit", "v": i } })
}

fn get(o: Value, p: &str) -> Value {
    json!({ "k": "get", "o": o, "p": { "k": "lit", "v": p } })
}

fn call(f: Value, a: Vec<Value>) -> Value {
    json!({ "k": "call", "f": f, "a": a })
}

fn global(n: &str) -> Value {
    json!({ "k": "global", "n": n })
}

/// `x[i] ?? undefined`: the fixture writes an argument left out as `null`.
fn arg(i: usize) -> Value {
    json!({ "k": "logic", "op": "??", "a": x(i), "b": { "k": "undef" } })
}

fn collator() -> Value {
    json!({ "k": "new", "f": get(global("Intl"), "Collator"), "a": [arg(0), arg(1)] })
}

fn string(v: Value) -> Value {
    call(global("String"), vec![v])
}

fn stringify(v: Value) -> Value {
    call(get(global("JSON"), "stringify"), vec![v])
}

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

/// What a call gives: the text, or `!` and the error.
fn run(p: &Logic, args: Value) -> String {
    let host = Host {
        env: json!({}),
        now: 0.0,
    };
    match p.render("f", &[args], &host) {
        Ok(html) => html
            .replace("&lt;", "<")
            .replace("&gt;", ">")
            .replace("&quot;", "\"")
            .replace("&#x27;", "'")
            .replace("&amp;", "&"),
        Err(e) => format!("!{e}"),
    }
}

#[test]
fn intl_collator_orders_and_resolves_as_node_does() {
    let text = std::fs::read_to_string(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/intl-collator.jsonl"
    ))
    .unwrap();
    // `new Intl.Collator(l, o).compare(a, b)`, and every tenth pair again as `a.localeCompare(b, l, o)`.
    let compare = program(string(call(get(collator(), "compare"), vec![x(2), x(3)])));
    let locale_compare = program(string(call(get(x(2), "localeCompare"), vec![x(3), arg(0), arg(1)])));
    let resolved = program(stringify(call(get(collator(), "resolvedOptions"), vec![])));
    let supported = program(stringify(call(
        get(get(global("Intl"), "Collator"), "supportedLocalesOf"),
        vec![x(0)],
    )));
    let (mut checked, mut wrong) = (0, Vec::new());
    let mut check = |got: String, expected: &str, what: String| {
        checked += 1;
        let same =
            got == expected || (expected.starts_with('!') && got.starts_with('!') && got.contains(&expected[1..]));
        if !same {
            wrong.push(format!("{what}\n    node:  {expected:?}\n    lyite: {got:?}"));
        }
    };
    for line in text.lines().skip(1) {
        let case: Value = serde_json::from_str(line).unwrap();
        let (l, o) = (case["l"].clone(), case["o"].clone());
        match case["k"].as_str() {
            Some("sort") => {
                let words = case["w"].as_array().unwrap();
                let signs: Vec<char> = case["c"].as_str().unwrap().chars().collect();
                for (i, pair) in words.windows(2).enumerate() {
                    let expected = if signs[i] == '<' { "-1" } else { "0" };
                    let args = json!([l, o, pair[0], pair[1]]);
                    check(run(&compare, args.clone()), expected, format!("compare {l} {o} {args}"));
                    let reversed = if expected == "-1" { "1" } else { "0" };
                    check(
                        run(&compare, json!([l, o, pair[1], pair[0]])),
                        reversed,
                        format!("compare {l} {o} reversed {args}"),
                    );
                    if i % 10 == 0 {
                        check(
                            run(&locale_compare, args.clone()),
                            expected,
                            format!("localeCompare {l} {o} {args}"),
                        );
                    }
                }
                let r = case["r"].as_str().unwrap();
                check(run(&resolved, json!([l, o])), r, format!("resolvedOptions {l} {o}"));
            }
            Some("ro") => {
                let r = case["r"].as_str().unwrap();
                check(run(&resolved, json!([l, o])), r, format!("resolvedOptions {l} {o}"));
            }
            Some("s") => {
                let r = case["r"].as_str().unwrap();
                check(run(&supported, json!([case["i"]])), r, "supportedLocalesOf".into());
            }
            _ => {}
        }
    }
    assert!(
        wrong.is_empty(),
        "{} of {checked} differ from Node:\n{}",
        wrong.len(),
        wrong.iter().take(30).cloned().collect::<Vec<_>>().join("\n")
    );
}
