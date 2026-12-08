//! `Intl.Segmenter` against what Node 22 with ICU 78.3 and CLDR 48 answers: every text recorded in
//! `fixtures/intl-segmenter.jsonl` is segmented again through a translated program and must give the same segments,
//! `isWordLike` values, `containing` results and resolved options.

use lyite::logic::{Host, Logic};
use serde_json::{json, Value};

fn var(n: &str) -> Value {
    json!({ "k": "var", "n": n })
}

fn lit(v: Value) -> Value {
    json!({ "k": "lit", "v": v })
}

fn get(o: Value, p: &str) -> Value {
    json!({ "k": "get", "o": o, "p": lit(json!(p)) })
}

fn x(i: usize) -> Value {
    json!({ "k": "get", "o": var("x"), "p": lit(json!(i)) })
}

fn call(f: Value, a: Vec<Value>) -> Value {
    json!({ "k": "call", "f": f, "a": a })
}

fn global(n: &str) -> Value {
    json!({ "k": "global", "n": n })
}

fn arr(items: Vec<Value>) -> Value {
    json!({ "k": "arr", "items": items })
}

fn cond(c: Value, t: Value, e: Value) -> Value {
    json!({ "k": "cond", "c": c, "t": t, "e": e })
}

fn is_undefined(v: Value) -> Value {
    json!({ "k": "bin", "op": "===", "a": v, "b": { "k": "undef" } })
}

fn arrow(param: &str, body: Vec<Value>) -> Value {
    json!({ "k": "fn", "fn": { "params": [{ "pat": { "k": "id", "n": param } }], "body": body, "arrow": true } })
}

fn let_(n: &str, v: Value) -> Value {
    json!({ "k": "let", "pat": { "k": "id", "n": n }, "v": v })
}

/// `x[i] ?? undefined`: the fixture writes an argument left out as `null`.
fn arg(i: usize) -> Value {
    json!({ "k": "logic", "op": "??", "a": x(i), "b": { "k": "undef" } })
}

/// The word-likeness the fixture writes: `1`, `0`, or (outside word granularity) nothing.
fn word_like(s: &str, absent: Value) -> Value {
    let w = get(var(s), "isWordLike");
    cond(is_undefined(w.clone()), absent, cond(w, lit(json!(1)), lit(json!(0))))
}

/// `function f(x)` that segments `x[2]` with `new Intl.Segmenter(x[0], x[1])` and writes what Node's probe wrote.
fn program() -> Logic {
    let segment = arrow(
        "s",
        vec![json!({ "k": "ret", "v": cond(
            is_undefined(get(var("s"), "isWordLike")),
            get(var("s"), "index"),
            arr(vec![get(var("s"), "index"), word_like("s", lit(Value::Null))]),
        ) })],
    );
    let containing = arrow(
        "i",
        vec![
            let_("c", call(get(var("segs"), "containing"), vec![var("i")])),
            json!({ "k": "ret", "v": cond(
                var("c"),
                arr(vec![
                    get(var("c"), "index"),
                    get(get(var("c"), "segment"), "length"),
                    word_like("c", lit(Value::Null)),
                ]),
                lit(Value::Null),
            ) }),
        ],
    );
    let result = arr(vec![
        get(var("ro"), "locale"),
        get(var("ro"), "granularity"),
        call(get(global("Array"), "from"), vec![var("segs"), segment]),
        call(get(x(3), "map"), vec![containing]),
    ]);
    // `x[2] ?? String.fromCharCode.apply(null, x[4])`.
    let units = call(
        get(get(global("String"), "fromCharCode"), "apply"),
        vec![lit(Value::Null), x(4)],
    );
    let text = json!({ "k": "logic", "op": "??", "a": x(2), "b": units });
    let p = json!({
        "version": 1,
        "entries": { "f": "m#f@0" },
        "globals": { "m#f@0": { "fn": {
            "params": [{ "pat": { "k": "id", "n": "x" } }],
            "body": [
                let_("g", json!({ "k": "new", "f": get(global("Intl"), "Segmenter"), "a": [arg(0), arg(1)] })),
                let_("segs", call(get(var("g"), "segment"), vec![text])),
                let_("ro", call(get(var("g"), "resolvedOptions"), vec![])),
                { "k": "ret", "v": call(get(global("JSON"), "stringify"), vec![result]) }
            ]
        } } }
    });
    Logic::from_json(&p.to_string()).unwrap()
}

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
fn intl_segmenter_segments_what_node_segments() {
    let text = std::fs::read_to_string(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/intl-segmenter.jsonl"
    ))
    .unwrap();
    let p = program();
    let (mut checked, mut wrong) = (0, Vec::new());
    for line in text.lines().skip(1) {
        let case: Value = serde_json::from_str(line).unwrap();
        let got = run(&p, json!([case["l"], case["o"], case["s"], case["c"], case["u"]]));
        let expected = case["r"].as_str().unwrap_or_default();
        checked += 1;
        let same =
            got == expected || (expected.starts_with('!') && got.starts_with('!') && got.contains(&expected[1..]));
        if !same {
            wrong.push(format!(
                "{} {} {}\n    node:  {expected}\n    lyite: {got}",
                case["l"], case["o"], case["s"]
            ));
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
    println!("{checked} texts segmented as Node segments them");
}
