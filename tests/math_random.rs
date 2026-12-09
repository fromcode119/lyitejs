//! `Math.random()` while a page renders: numbers in [0, 1) that differ from call to call and from process to process.

use lyite::logic::{Host, Logic};
use serde_json::json;

const CALLS: usize = 2000;

/// `function f() { return [Math.random(), Math.random(), ...]; }`
fn program() -> Logic {
    let call = json!({ "k": "call", "f": { "k": "get", "o": { "k": "global", "n": "Math" }, "p": { "k": "lit", "v": "random" }, "opt": false, "chain": false },
        "a": [], "opt": false, "chain": false });
    let body = json!([{ "k": "ret", "v": { "k": "arr", "items": vec![call; CALLS] } }]);
    let p = json!({
        "version": 1,
        "entries": { "f": "m#f@0" },
        "globals": { "m#f@0": { "fn": { "params": [], "body": body, "arrow": false, "name": "f" } } },
        "modules": {}, "inits": {}, "effects": { "m": [] }, "boot": { "f": [] }, "problems": []
    });
    Logic::from_json(&p.to_string()).unwrap()
}

fn draw() -> Vec<f64> {
    let out = program()
        .render(
            "f",
            &[],
            &Host {
                env: json!({}),
                now: 0.0,
            },
        )
        .unwrap();
    out.split("<!-- -->")
        .map(|x| x.parse::<f64>().unwrap_or_else(|_| panic!("not a number: {x}")))
        .collect()
}

#[test]
fn numbers_are_in_the_unit_interval_and_spread_over_it() {
    let xs = draw();
    assert_eq!(xs.len(), CALLS);
    assert!(xs.iter().all(|x| (0.0..1.0).contains(x)));
    let mean = xs.iter().sum::<f64>() / xs.len() as f64;
    assert!((0.45..0.55).contains(&mean), "mean {mean}");
    let mut sorted = xs.clone();
    sorted.sort_by(|a, b| a.partial_cmp(b).unwrap());
    sorted.dedup();
    assert_eq!(sorted.len(), xs.len(), "a number came twice");
}

#[test]
fn a_second_render_goes_on_from_the_first() {
    let first = draw();
    let second = draw();
    assert_ne!(first, second);
}
