//! Without its ICU data file, collation is refused by name rather than done some other way.

use lyite::logic::{Host, Logic};
use serde_json::json;

#[test]
fn collation_without_its_data_file_is_refused_by_name() {
    std::env::set_var(
        "LYITE_ICU_DATA",
        concat!(env!("CARGO_MANIFEST_DIR"), "/data/no-such-file.dat"),
    );
    let compare = json!({ "k": "call",
        "f": { "k": "get", "o": { "k": "lit", "v": "a" }, "p": { "k": "lit", "v": "localeCompare" } },
        "a": [{ "k": "lit", "v": "b" }] });
    let p = json!({
        "version": 1,
        "entries": { "f": "m#f@0" },
        "globals": { "m#f@0": { "fn": {
            "params": [],
            "body": [{ "k": "ret", "v": { "k": "call", "f": { "k": "global", "n": "String" }, "a": [compare] } }]
        } } }
    });
    let host = Host {
        env: json!({}),
        now: 0.0,
    };
    let got = Logic::from_json(&p.to_string()).unwrap().render("f", &[], &host);
    match got {
        Err(e) if e.contains("Intl.Collator") && e.contains("no-such-file.dat") => {}
        other => panic!("{other:?}"),
    }
}
