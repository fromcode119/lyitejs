//! `Intl.NumberFormat` against what Node 22 with ICU 78.3 and CLDR 48 answers: every call recorded in
//! `fixtures/intl-number-format.jsonl` is made again through a translated program and must give the same text.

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

fn number_format() -> Value {
    json!({ "k": "new", "f": get(global("Intl"), "NumberFormat"), "a": [arg(0), arg(1)] })
}

fn stringify(v: Value) -> Value {
    call(get(global("JSON"), "stringify"), vec![v])
}

/// `x[3] ? x[2] : Number(x[2])`: a number is written as a string in the fixture, a string is marked `s:`.
fn value() -> Value {
    json!({ "k": "cond", "c": x(3), "t": x(2), "e": call(global("Number"), vec![x(2)]) })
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

/// What a call gives, as the fixture writes it: the text, or `!` and the error.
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

/// `x[i + 2] ? undefined : x[i + 1] ? x[i] : Number(x[i])`: an end of a range, `u` in the fixture when undefined.
fn range_end(i: usize) -> Value {
    json!({ "k": "cond", "c": x(i + 2), "t": { "k": "undef" },
        "e": { "k": "cond", "c": x(i + 1), "t": x(i), "e": call(global("Number"), vec![x(i)]) } })
}

/// An end of a range as the program takes it: the value, whether it is a string, whether it is undefined.
fn range_args(n: &Value) -> (Value, bool, bool) {
    if n.as_str() == Some("u") {
        return (json!(null), false, true);
    }
    let (v, text) = number(n);
    (v, text, false)
}

fn number(n: &Value) -> (Value, bool) {
    let text = n.as_str().unwrap_or_default();
    match text.strip_prefix("s:") {
        Some(s) => (json!(s), true),
        None => (json!(text), false),
    }
}

#[test]
fn intl_number_format_writes_what_node_writes() {
    compare("intl-number-format.jsonl");
}

#[test]
fn intl_number_format_writes_units_as_node_does() {
    compare("intl-number-format-unit.jsonl");
}

#[test]
fn intl_number_format_writes_compact_and_scientific_notation_as_node_does() {
    compare("intl-number-format-notation.jsonl");
}

#[test]
fn intl_number_format_writes_ranges_as_node_does() {
    compare("intl-number-format-range.jsonl");
}

#[test]
fn intl_number_format_writes_other_numbering_systems_as_node_does() {
    compare("intl-number-format-numbering.jsonl");
}

/// Makes every call a fixture records again and compares what it gives with what Node gave.
fn compare(fixture: &str) {
    let text = std::fs::read_to_string(format!("{}/tests/fixtures/{fixture}", env!("CARGO_MANIFEST_DIR"))).unwrap();
    let format = program(call(get(number_format(), "format"), vec![value()]));
    let parts = program(stringify(call(get(number_format(), "formatToParts"), vec![value()])));
    let resolved = program(stringify(call(get(number_format(), "resolvedOptions"), vec![])));
    let make = program(json!({ "k": "seq", "items": [number_format(), { "k": "lit", "v": "ok" }] }));
    let supported = program(stringify(call(
        get(get(global("Intl"), "NumberFormat"), "supportedLocalesOf"),
        vec![arg(0)],
    )));
    let range = program(call(
        get(number_format(), "formatRange"),
        vec![range_end(2), range_end(5)],
    ));
    let range_parts = program(stringify(call(
        get(number_format(), "formatRangeToParts"),
        vec![range_end(2), range_end(5)],
    )));
    let to_locale = program(call(get(value(), "toLocaleString"), vec![arg(0), arg(1)]));
    let (mut checked, mut wrong) = (0, Vec::new());
    let about: Value = serde_json::from_str(text.lines().next().unwrap()).unwrap();
    for line in text.lines().skip(1) {
        let case: Value = serde_json::from_str(line).unwrap();
        let (l, o) = (case["l"].clone(), case["o"].clone());
        let mut check = |got: String, expected: &Value, call: String| {
            checked += 1;
            let expected = expected.as_str().unwrap_or_default();
            // An error is compared by its type and message.
            let same =
                got == expected || (expected.starts_with('!') && got.starts_with('!') && got.contains(&expected[1..]));
            if !same {
                wrong.push(format!("{call}\n    node:  {expected:?}\n    lyite: {got:?}"));
            }
        };
        if case.get("f").is_some() || case.get("p").is_some() {
            // A line without `n` formats the values the first line lists.
            let n = if case.get("n").is_some() {
                &case["n"]
            } else {
                &about["n"]
            };
            let numbers: Vec<Value> = match n {
                Value::Array(items) => items.clone(),
                one => vec![one.clone()],
            };
            let expected: Vec<Value> = match &case["r"] {
                Value::Array(items) => items.clone(),
                one => vec![one.clone()],
            };
            let p = if case.get("f").is_some() { &format } else { &parts };
            for (n, e) in numbers.iter().zip(&expected) {
                let (v, is_text) = number(n);
                let got = run(p, json!([l, o, v, is_text]));
                check(got, e, format!("{l} {o} {n}"));
            }
        } else if case.get("r1").is_some() {
            check(
                run(&resolved, json!([l, o])),
                &case["r"],
                format!("resolvedOptions {l} {o}"),
            );
        } else if case.get("g").is_some() || case.get("q").is_some() {
            let p = if case.get("g").is_some() { &range } else { &range_parts };
            let pairs = case["n"].as_array().cloned().unwrap_or_default();
            let expected = case["r"].as_array().cloned().unwrap_or_default();
            for (pair, e) in pairs.iter().zip(&expected) {
                let (a, at, au) = range_args(&pair[0]);
                let (b, bt, bu) = range_args(&pair[1]);
                let got = run(p, json!([l, o, a, at, au, b, bt, bu]));
                check(got, e, format!("range {l} {o} {pair}"));
            }
        } else if case.get("e").is_some() {
            check(run(&make, json!([l, o])), &case["r"], format!("new {l} {o}"));
        } else if case.get("s").is_some() {
            check(
                run(&supported, json!([l])),
                &case["r"],
                format!("supportedLocalesOf {l}"),
            );
        } else if case.get("t").is_some() {
            let (v, _) = number(&case["n"]);
            check(
                run(&to_locale, json!([l, o, v, false])),
                &case["r"],
                format!("toLocaleString {l} {o} {v}"),
            );
        }
    }
    if let (Ok(path), false) = (std::env::var("LYITE_DIFF_OUT"), wrong.is_empty()) {
        std::fs::write(path, wrong.join("\n")).unwrap();
    }
    assert!(
        wrong.is_empty(),
        "{} of {checked} differ from Node:\n{}",
        wrong.len(),
        wrong.iter().take(40).cloned().collect::<Vec<_>>().join("\n")
    );
    println!("{checked} calls identical to Node");
}
