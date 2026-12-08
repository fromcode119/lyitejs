//! Key hashes are seeded at random per process, so that keys from request data cannot be picked to collide. Nothing
//! is ordered by hash: the same program must print the same keys in the same order under any seed. Each seed needs
//! its own process, so the test runs this file's `under_a_seed` again as a child, once per seed.

use lyite::logic::{Host, Logic};
use serde_json::{json, Value};

const SEED_VAR: &str = "LYITE_TEST_HASH_SEED";

fn var(n: &str) -> Value {
    json!({ "k": "var", "n": n })
}

fn lit(v: Value) -> Value {
    json!({ "k": "lit", "v": v })
}

fn add(a: Value, b: Value) -> Value {
    json!({ "k": "bin", "op": "+", "a": a, "b": b })
}

fn call(o: Value, name: &str, args: Vec<Value>) -> Value {
    json!({ "k": "call", "f": { "k": "get", "o": o, "p": lit(json!(name)) }, "a": args })
}

/// `let out = ""; for (const k in x) out = out + k + ","; x.late = 1; x[0] = 1;
///  return out + "|" + Object.keys(x).join(",") + "|" + JSON.stringify(x);`
fn program() -> Logic {
    let assign = |t: Value, v: Value| json!({ "k": "expr", "v": { "k": "assign", "op": "=", "t": t, "v": v } });
    let member = |p: Value| json!({ "k": "get", "o": var("x"), "p": p });
    let body = json!([
        { "k": "let", "pat": { "k": "id", "n": "out" }, "v": lit(json!("")) },
        { "k": "for-in", "pat": { "k": "id", "n": "k" }, "of": var("x"), "body": [
            assign(var("out"), add(add(var("out"), var("k")), lit(json!(","))))
        ] },
        assign(member(lit(json!("late"))), lit(json!(1))),
        assign(member(lit(json!(0))), lit(json!(1))),
        { "k": "ret", "v": add(add(add(add(var("out"), lit(json!("|"))),
            call(call(json!({ "k": "global", "n": "Object" }), "keys", vec![var("x")]), "join", vec![lit(json!(","))])),
            lit(json!("|"))),
            call(json!({ "k": "global", "n": "JSON" }), "stringify", vec![var("x")])) }
    ]);
    let p = json!({
        "version": 1,
        "entries": { "f": "m#f@0" },
        "globals": { "m#f@0": { "fn": { "params": [{ "pat": { "k": "id", "n": "x" } }], "body": body } } }
    });
    Logic::from_json(&p.to_string()).unwrap()
}

/// An object with more keys than are searched without an index, in an order no hash would give, and with
/// integer-like keys that must come first.
fn data() -> Value {
    let mut o = serde_json::Map::new();
    for i in (0..40).rev() {
        o.insert(format!("key{i}"), json!(i));
    }
    o.insert("7".into(), json!("seven"));
    o.insert("zeta".into(), json!(true));
    o.insert("alpha".into(), json!(null));
    Value::Object(o)
}

/// Run as a child with a seed: prints the seed's hash of one text, then what the program renders.
#[test]
fn under_a_seed() {
    let Ok(seed) = std::env::var(SEED_VAR) else {
        return;
    };
    assert!(lyite::logic::jstr::fix_seed_for_tests(seed.parse().unwrap()));
    let out = program()
        .render(
            "f",
            &[data()],
            &Host {
                env: json!({}),
                now: 0.0,
            },
        )
        .unwrap();
    println!("HASH {}", lyite::logic::jstr::text_hash("key1"));
    println!("OUT {out}");
}

fn child(seed: u64) -> (String, String) {
    let out = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "under_a_seed", "--nocapture", "--test-threads=1"])
        .env(SEED_VAR, seed.to_string())
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let text = String::from_utf8(out.stdout).unwrap();
    let line = |tag: &str| {
        text.lines()
            .find_map(|l| l.find(tag).map(|at| &l[at + tag.len()..]))
            .unwrap_or_else(|| panic!("no {tag} in {text}"))
            .to_string()
    };
    (line("HASH "), line("OUT "))
}

#[test]
fn key_order_is_the_same_under_any_seed() {
    let (hash_a, out_a) = child(1);
    let (hash_b, out_b) = child(0x5eed_0fad_1ffe_02e4);
    assert_ne!(hash_a, hash_b, "the two seeds should hash the same text differently");
    assert_eq!(out_a, out_b);
    let keys: Vec<String> = std::iter::once("7".to_string())
        .chain((0..40).rev().map(|i| format!("key{i}")))
        .chain(["zeta".to_string(), "alpha".to_string()])
        .collect();
    let for_in = keys.iter().map(|k| format!("{k},")).collect::<String>();
    let all = ["0", "7"]
        .into_iter()
        .map(String::from)
        .chain(keys.iter().skip(1).cloned())
        .chain(["late".to_string()])
        .collect::<Vec<_>>()
        .join(",");
    assert!(
        out_a.starts_with(&format!("{for_in}|{all}|{{\"0\":1,\"7\":\"seven\",\"key39\":39,")),
        "{out_a}"
    );
}
