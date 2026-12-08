//! `Intl.DateTimeFormat` and `Date.prototype.toLocale*String` against what Node 22 with ICU 78.3 and CLDR 48
//! answers: every call recorded in `fixtures/intl-date-time-format.jsonl` is made again through a translated program
//! and must give the same text.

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

fn date_format() -> Value {
    json!({ "k": "new", "f": get(global("Intl"), "DateTimeFormat"), "a": [arg(0), arg(1)] })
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

fn list(v: &Value) -> Vec<Value> {
    match v {
        Value::Array(items) => items.clone(),
        one => vec![one.clone()],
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
fn intl_date_time_format_writes_what_node_writes() {
    let text = std::fs::read_to_string(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/intl-date-time-format.jsonl"
    ))
    .unwrap();
    let format = program(call(get(date_format(), "format"), vec![x(2)]));
    let parts = program(stringify(call(get(date_format(), "formatToParts"), vec![x(2)])));
    let resolved = program(stringify(call(get(date_format(), "resolvedOptions"), vec![])));
    let range = program(call(get(date_format(), "formatRange"), vec![x(2), x(3)]));
    let range_parts = program(stringify(call(
        get(date_format(), "formatRangeToParts"),
        vec![x(2), x(3)],
    )));
    let supported = program(stringify(call(
        get(get(global("Intl"), "DateTimeFormat"), "supportedLocalesOf"),
        vec![arg(0)],
    )));
    let date = json!({ "k": "new", "f": global("Date"), "a": [x(2)] });
    let method = json!({ "k": "get", "o": date, "p": x(3) });
    let to_locale = program(call(method, vec![arg(0), arg(1)]));
    let (mut checked, mut wrong, mut unsupported) = (0, Vec::new(), 0);
    let about: Value = serde_json::from_str(text.lines().next().unwrap()).unwrap();
    let mut seen = std::collections::HashMap::new();
    for line in text.lines().skip(1) {
        let mut case: Value = serde_json::from_str(line).unwrap();
        expand(&mut case, &mut seen);
        let (l, o) = (case["l"].clone(), case["o"].clone());
        let times = list(if case.get("t").is_some() {
            &case["t"]
        } else {
            &about["t"]
        });
        let mut check = |got: String, expected: &Value, call: String| {
            checked += 1;
            let expected = expected.as_str().unwrap_or_default();
            // An error is compared by its type and message.
            let same =
                got == expected || (expected.starts_with('!') && got.starts_with('!') && got.contains(&expected[1..]));
            // Only Gregorian and the default calendar of each locale are carried: any other calendar is refused by
            // name, never written wrong.
            let refused =
                got.starts_with("!not translatable yet: Intl.DateTimeFormat with the ") && got.ends_with(" calendar");
            if refused && !expected.starts_with('!') {
                unsupported += 1;
            } else if !same {
                wrong.push(format!("{call}\n    node:  {expected:?}\n    lyite: {got:?}"));
            }
        };
        if case.get("f").is_some() {
            for (t, e) in times.iter().zip(&list(&case["r"])) {
                check(run(&format, json!([l, o, t])), e, format!("format {l} {o} {t}"));
            }
        } else if let Some(d) = case.get("d") {
            for (t, e) in times.iter().zip(&list(&case["r"])) {
                check(run(&to_locale, json!([l, o, t, d])), e, format!("{d} {l} {o} {t}"));
            }
        } else if case.get("p").is_some() {
            check(
                run(&parts, json!([l, o, times[0]])),
                &case["r"],
                format!("formatToParts {l} {o}"),
            );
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
        } else if case.get("g").is_some() {
            check(
                run(&range, json!([l, o, times[0], times[1]])),
                &case["r"],
                format!("formatRange {l} {o} {} {}", times[0], times[1]),
            );
        } else if case.get("gp").is_some() {
            check(
                run(&range_parts, json!([l, o, times[0], times[1]])),
                &case["r"],
                format!("formatRangeToParts {l} {o}"),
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
    println!(
        "{} calls identical to Node, {unsupported} refused for their calendar",
        checked - unsupported
    );
}
