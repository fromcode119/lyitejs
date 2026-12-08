//! `String.prototype.normalize` against what Node 22 with ICU 78.3 answers (`fixtures/normalize.jsonl`).

use lyite::logic::{Host, Logic};
use serde_json::{json, Value};

/// `function f(x) { return JSON.stringify(["NFC", "NFD", "NFKC", "NFKD"].map(f => x.normalize(f))); }`.
fn program() -> Logic {
    let x = json!({ "k": "var", "n": "x" });
    let form = |f: &str| json!({ "k": "call", "f": { "k": "get", "o": x, "p": { "k": "lit", "v": "normalize" } }, "a": [{ "k": "lit", "v": f }] });
    let list = json!({ "k": "arr", "items": [form("NFC"), form("NFD"), form("NFKC"), form("NFKD")] });
    let p = json!({
        "version": 1,
        "entries": { "f": "m#f@0" },
        "globals": { "m#f@0": { "fn": {
            "params": [{ "pat": { "k": "id", "n": "x" } }],
            "body": [{ "k": "ret", "v": { "k": "call", "f": { "k": "get", "o": { "k": "global", "n": "JSON" }, "p": { "k": "lit", "v": "stringify" } }, "a": [list] } }]
        } } }
    });
    Logic::from_json(&p.to_string()).unwrap()
}

#[test]
fn normalize_writes_what_node_writes() {
    let text = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/normalize.jsonl")).unwrap();
    let p = program();
    let host = Host {
        env: json!({}),
        now: 0.0,
    };
    let (mut checked, mut wrong) = (0, Vec::new());
    for line in text.lines().skip(1) {
        let case: Value = serde_json::from_str(line).unwrap();
        let got = p.render("f", &[case["s"].clone()], &host).map(|html| {
            html.replace("&lt;", "<")
                .replace("&gt;", ">")
                .replace("&quot;", "\"")
                .replace("&#x27;", "'")
                .replace("&amp;", "&")
        });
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
    println!("{checked} texts normalized as Node does");
}
