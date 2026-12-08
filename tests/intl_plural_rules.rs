//! `Intl.PluralRules` against what Node 22 with ICU 78.3 and CLDR 48 answers: every call recorded in
//! `fixtures/intl-plural-rules.jsonl` is made again through a translated program and must give the same text.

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

/// `Number(x[i])`: numbers are written as strings, so that NaN, the infinities and -0 survive JSON.
fn number(i: usize) -> Value {
    call(global("Number"), vec![x(i)])
}

fn rules() -> Value {
    json!({ "k": "new", "f": get(global("Intl"), "PluralRules"), "a": [arg(0), arg(1)] })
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

/// A case written as `"same": "<locale>"` gives what the same call gave for that locale, written earlier in the file.
fn expand(case: &mut Value, seen: &mut std::collections::HashMap<String, Value>) {
    let Some(obj) = case.as_object_mut() else {
        return;
    };
    let Some(l) = obj.get("l").and_then(Value::as_str).map(str::to_string) else {
        return;
    };
    let same = obj.shift_remove("same");
    let mut rest = obj.clone();
    rest.shift_remove("l");
    rest.shift_remove("r");
    let rest = Value::Object(rest).to_string();
    if let Some(Value::String(s)) = same {
        let r = seen[&format!("{s}\t{rest}")].clone();
        obj.insert("r".into(), r);
    }
    if let Some(r) = obj.get("r") {
        seen.entry(format!("{l}\t{rest}")).or_insert_with(|| r.clone());
    }
}

#[test]
fn intl_plural_rules_select_what_node_selects() {
    let text = std::fs::read_to_string(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/intl-plural-rules.jsonl"
    ))
    .unwrap();
    let select = program(call(get(rules(), "select"), vec![number(2)]));
    // A pair the fixture lists as text is passed as what it was made from: `""` undefined, `"NaN"` a string that
    // converts to NaN.
    let range = program(call(get(rules(), "selectRange"), vec![arg(2), arg(3)]));
    let resolved = program(stringify(call(get(rules(), "resolvedOptions"), vec![])));
    let supported = program(stringify(call(
        get(get(global("Intl"), "PluralRules"), "supportedLocalesOf"),
        vec![arg(0)],
    )));
    let (mut checked, mut wrong) = (0, Vec::new());
    let about: Value = serde_json::from_str(text.lines().next().unwrap()).unwrap();
    let mut seen = std::collections::HashMap::new();
    let mut check = |got: String, expected: &Value, call: String| {
        checked += 1;
        let expected = expected.as_str().unwrap_or_default();
        let same =
            got == expected || (expected.starts_with('!') && got.starts_with('!') && got.contains(&expected[1..]));
        if !same {
            wrong.push(format!("{call}\n    node:  {expected:?}\n    lyite: {got:?}"));
        }
    };
    for line in text.lines().skip(1) {
        let mut case: Value = serde_json::from_str(line).unwrap();
        expand(&mut case, &mut seen);
        let (l, o) = (case["l"].clone(), case["o"].clone());
        if case.get("f").is_some() {
            let times = case.get("t").unwrap_or(&about["t"]).as_array().unwrap().clone();
            for (t, e) in times.iter().zip(case["r"].as_array().unwrap()) {
                check(run(&select, json!([l, o, t])), e, format!("select {l} {o} {t}"));
            }
        } else if case.get("g").is_some() {
            for (t, e) in case["t"].as_array().unwrap().iter().zip(case["r"].as_array().unwrap()) {
                let pair: Vec<Value> = match t {
                    Value::Array(p) => p
                        .iter()
                        .map(|v| json!(v.as_str().unwrap().parse::<f64>().unwrap()))
                        .collect(),
                    Value::String(s) => {
                        let (a, b) = s.split_once(',').unwrap();
                        let v = |s: &str| match s {
                            "" => Value::Null,
                            "NaN" => json!("NaN"),
                            n => json!(n.parse::<f64>().unwrap()),
                        };
                        vec![v(a), v(b)]
                    }
                    _ => unreachable!(),
                };
                check(
                    run(&range, json!([l, o, pair[0], pair[1]])),
                    e,
                    format!("selectRange {l} {o} {t}"),
                );
            }
        } else if case.get("r1").is_some() {
            check(
                run(&resolved, json!([l, o])),
                &case["r"],
                format!("resolvedOptions {l} {o}"),
            );
        } else if case.get("s").is_some() {
            check(
                run(&supported, json!([l])),
                &case["r"],
                format!("supportedLocalesOf {l}"),
            );
        }
    }
    if let Ok(path) = std::env::var("LYITE_GRID_OUT") {
        std::fs::write(path, wrong.join("\n")).unwrap();
    }
    let only = std::env::var("LYITE_GRID_SHOW")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(40);
    assert!(
        wrong.is_empty(),
        "{} of {checked} differ from Node:\n{}",
        wrong.len(),
        wrong.iter().take(only).cloned().collect::<Vec<_>>().join("\n")
    );
    println!("{checked} calls identical to Node");
}
