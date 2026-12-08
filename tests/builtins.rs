//! `compiler/src/builtins.json` tells the compiler which built-ins the runtime provides. It must say what the
//! runtime answers now: a built-in added or removed here without regenerating it (`lyite-compile builtins`) fails
//! this test, so a translation never names as missing what a render has, or lets through what it lacks.

use lyite::logic::registry::{probe, Candidates};

#[test]
fn the_compilers_list_of_builtins_is_what_the_runtime_provides() {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("compiler/src/builtins.json");
    // A copy of the crate without the compiler has nothing to compare.
    let Ok(text) = std::fs::read_to_string(&path) else {
        return;
    };
    let file: serde_json::Value = serde_json::from_str(&text).unwrap();
    let flags = |o: &serde_json::Value| -> Vec<(String, bool)> {
        o.as_object()
            .unwrap()
            .iter()
            .map(|(k, v)| (k.clone(), v.as_bool().unwrap()))
            .collect()
    };
    let mut expected: Vec<(String, Vec<(String, bool)>)> = vec![("globalThis".into(), flags(&file["globals"]))];
    for (owner, members) in file["members"].as_object().unwrap() {
        expected.push((owner.clone(), flags(members)));
    }
    let candidates: Candidates = expected
        .iter()
        .map(|(owner, list)| (owner.clone(), list.iter().map(|(m, _)| m.clone()).collect()))
        .collect();
    let provided = probe(&candidates).unwrap();
    let mut wrong = Vec::new();
    for (owner, list) in &expected {
        let has = provided[owner]
            .as_ref()
            .unwrap_or_else(|| panic!("{owner} could not be probed"));
        for (member, said) in list {
            if has.contains(member) != *said {
                wrong.push(format!("{owner}.{member}: the list says {said}, the runtime {}", !said));
            }
        }
    }
    assert!(
        wrong.is_empty(),
        "run `node compiler/src/cli.ts builtins target/release/lyite`:\n{}",
        wrong.join("\n")
    );
}

#[test]
fn a_missing_builtin_is_not_provided_and_a_present_one_is() {
    let candidates: Candidates = [
        ("globalThis", vec!["Array", "NoSuchGlobal"]),
        ("Intl", vec!["Locale", "NoSuchFormat"]),
        ("String.prototype", vec!["trim", "noSuchMethod"]),
        ("Intl.NoSuchFormat.prototype", vec!["format"]),
    ]
    .into_iter()
    .map(|(o, m)| (o.to_string(), m.into_iter().map(String::from).collect()))
    .collect();
    let provided = probe(&candidates).unwrap();
    let has = |o: &str| provided[o].clone().unwrap();
    assert_eq!(has("globalThis"), ["Array"]);
    assert_eq!(has("Intl"), ["Locale"]);
    assert_eq!(has("String.prototype"), ["trim"]);
    // The constructor is missing, so is everything its instances would have.
    assert!(has("Intl.NoSuchFormat.prototype").is_empty());
}
