//! Translated programs: values from data must not crash the server or break out of the HTML.

use lyite::logic::{Host, Logic};
use serde_json::{json, Value};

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

fn run(ret: Value, x: Value) -> Result<String, String> {
    program(ret).render(
        "f",
        &[x],
        &Host {
            env: json!({}),
            now: 0.0,
        },
    )
}

fn global_call(name: &str) -> Value {
    json!({ "k": "call", "f": { "k": "global", "n": name }, "a": [{ "k": "var", "n": "x" }] })
}

fn method_call(name: &str, arg: Value) -> Value {
    json!({ "k": "call", "f": { "k": "get", "o": { "k": "var", "n": "x" }, "p": { "k": "lit", "v": name } }, "a": [arg] })
}

#[test]
fn percent_followed_by_a_multibyte_character_is_a_uri_error_not_a_crash() {
    let err = run(global_call("decodeURIComponent"), json!("%é1")).unwrap_err();
    assert!(err.contains("URIError"), "{err}");
    let err = run(global_call("decodeURIComponent"), json!("abc%")).unwrap_err();
    assert!(err.contains("URIError"), "{err}");
    assert_eq!(
        run(global_call("decodeURIComponent"), json!("a%20b%C3%A9")).unwrap(),
        "a b\u{e9}"
    );
}

#[test]
fn url_search_params_with_a_broken_escape_keep_the_text() {
    let params = json!({ "k": "new", "f": { "k": "global", "n": "URLSearchParams" }, "a": [{ "k": "var", "n": "x" }] });
    let get = json!({ "k": "call", "f": { "k": "get", "o": params, "p": { "k": "lit", "v": "get" } }, "a": [{ "k": "lit", "v": "q" }] });
    assert_eq!(run(get, json!("q=%é%4")).unwrap(), "%\u{e9}%4");
}

#[test]
fn a_tag_name_from_data_cannot_break_out_of_the_tag() {
    let el = json!({ "k": "el", "type": { "k": "var", "n": "x" }, "props": [], "children": [] });
    let err = run(el.clone(), json!("img src=x onerror=alert(1)")).unwrap_err();
    assert!(err.contains("Invalid tag"), "{err}");
    assert_eq!(run(el, json!("my-el")).unwrap(), "<my-el></my-el>");
}

#[test]
fn huge_strings_and_arrays_are_refused() {
    let err = run(method_call("repeat", json!({ "k": "lit", "v": 1e12 })), json!("ab")).unwrap_err();
    assert!(err.contains("RangeError"), "{err}");
    let err = run(method_call("padStart", json!({ "k": "lit", "v": 1e12 })), json!("ab")).unwrap_err();
    assert!(err.contains("RangeError"), "{err}");
    let new_array = json!({ "k": "new", "f": { "k": "global", "n": "Array" }, "a": [{ "k": "var", "n": "x" }] });
    assert!(run(new_array.clone(), json!(4e9)).is_err());
    assert!(run(new_array, json!(-1)).unwrap_err().contains("RangeError"));
    let set_length = json!({ "k": "assign", "op": "=", "t": { "k": "get", "o": { "k": "var", "n": "x" }, "p": { "k": "lit", "v": "length" } }, "v": { "k": "lit", "v": 4e9 } });
    assert!(run(set_length, json!([])).is_err());
    let substr = method_call("substr", json!({ "k": "lit", "v": 1 }));
    let substr = json!({ "k": "call", "f": substr["f"], "a": [{ "k": "lit", "v": 1 }, { "k": "lit", "v": 1.8e19 }] });
    assert_eq!(run(substr, json!("abc")).unwrap(), "bc");
}

#[test]
fn regular_expressions_built_from_data_are_bounded() {
    let new_re = json!({ "k": "new", "f": { "k": "global", "n": "RegExp" }, "a": [{ "k": "var", "n": "x" }] });
    let err = run(new_re, json!("(a{1000}){1000}")).unwrap_err();
    assert!(err.contains("not translatable yet"), "{err}");
    // Short patterns that would translate or compile to something huge, and a long one, are refused quickly.
    let new_re_u = json!({ "k": "new", "f": { "k": "global", "n": "RegExp" }, "a": [{ "k": "var", "n": "x" }, { "k": "lit", "v": "u" }] });
    let started = std::time::Instant::now();
    for pattern in [
        "[\\p{L}\\p{N}]{1000}".to_string(),
        "\\p{L}".repeat(4000),
        "[\\p{L}\\p{N}]".repeat(1000),
        "a".repeat(1 << 16),
    ] {
        let err = run(new_re_u.clone(), json!(pattern)).unwrap_err();
        assert!(err.contains("not translatable yet"), "{err}");
    }
    assert!(
        started.elapsed() < std::time::Duration::from_secs(5),
        "{:?}",
        started.elapsed()
    );
}

#[test]
fn one_render_cannot_build_a_huge_string() {
    // 40 MB is legal JavaScript, but past what a server render may build.
    let err = run(method_call("repeat", json!({ "k": "lit", "v": 20e6 })), json!("ab")).unwrap_err();
    assert!(err.contains("not translatable yet") && err.contains("MB"), "{err}");
    let doubled = json!({ "k": "bin", "op": "+", "a": { "k": "var", "n": "x" }, "b": { "k": "var", "n": "x" } });
    assert!(run(doubled, json!("a".repeat(20 << 20))).unwrap_err().contains("MB"));
    assert_eq!(
        run(method_call("repeat", json!({ "k": "lit", "v": 3 })), json!("ab")).unwrap(),
        "ababab"
    );
}

/// `function f(x) { return f(x); }`, called on a thread with a small native stack, as a server thread has.
#[test]
fn endless_recursion_is_a_range_error_not_a_crashed_process() {
    let p = json!({
        "version": 1,
        "entries": { "f": "m#f@0" },
        "globals": { "m#f@0": { "fn": {
            "params": [{ "pat": { "k": "id", "n": "x" } }],
            "body": [{ "k": "ret", "v": { "k": "call", "f": { "k": "ref", "id": "m#f@0" }, "a": [{ "k": "var", "n": "x" }] } }]
        } } }
    });
    let text = p.to_string();
    let err = std::thread::Builder::new()
        .stack_size(2 << 20)
        .spawn(move || {
            Logic::from_json(&text).unwrap().render(
                "f",
                &[json!(1)],
                &Host {
                    env: json!({}),
                    now: 0.0,
                },
            )
        })
        .unwrap()
        .join()
        .unwrap()
        .unwrap_err();
    assert!(err.contains("Maximum call stack size exceeded"), "{err}");
}

#[test]
fn a_cycle_in_json_stringify_is_a_type_error() {
    // x.self = x; return JSON.stringify(x)
    let set_self = json!({ "k": "assign", "op": "=", "t": { "k": "get", "o": { "k": "var", "n": "x" }, "p": { "k": "lit", "v": "self" } }, "v": { "k": "var", "n": "x" } });
    let stringify = json!({ "k": "call", "f": { "k": "get", "o": { "k": "global", "n": "JSON" }, "p": { "k": "lit", "v": "stringify" } }, "a": [{ "k": "var", "n": "x" }] });
    let err = run(json!({ "k": "seq", "items": [set_self, stringify] }), json!({})).unwrap_err();
    assert!(err.contains("circular"), "{err}");
    // The same object twice, not a cycle, is fine.
    let twice = json!({ "k": "call", "f": stringify["f"], "a": [{ "k": "arr", "items": [{ "k": "var", "n": "x" }, { "k": "var", "n": "x" }] }] });
    assert_eq!(run(twice, json!({ "a": 1 })).unwrap(), r#"[{"a":1},{"a":1}]"#);
}

#[test]
fn joining_many_copies_of_a_big_string_stops_before_building_it() {
    // new Array(64).fill(x).join("")  with x of 1 MB: 64 MB, past the 32 MB limit.
    let filled = json!({ "k": "call", "f": { "k": "get", "o": { "k": "new", "f": { "k": "global", "n": "Array" }, "a": [{ "k": "lit", "v": 64 }] }, "p": { "k": "lit", "v": "fill" } }, "a": [{ "k": "var", "n": "x" }] });
    let joined = json!({ "k": "call", "f": { "k": "get", "o": filled, "p": { "k": "lit", "v": "join" } }, "a": [{ "k": "lit", "v": "" }] });
    assert!(run(joined, json!("a".repeat(1 << 20))).unwrap_err().contains("MB"));
}

/// `function f(n) { return n > 0 ? f(n - 1) : "deep"; }`: ordinary deep code still runs on a 2 MB thread.
#[test]
#[cfg_attr(
    debug_assertions,
    ignore = "an unoptimised build spends many times the native stack per call; run with --release"
)]
fn deep_but_finite_recursion_still_runs() {
    let n = json!({ "k": "var", "n": "x" });
    let p = json!({
        "version": 1,
        "entries": { "f": "m#f@0" },
        "globals": { "m#f@0": { "fn": {
            "params": [{ "pat": { "k": "id", "n": "x" } }],
            "body": [{ "k": "ret", "v": { "k": "cond",
                "c": { "k": "bin", "op": ">", "a": n, "b": { "k": "lit", "v": 0 } },
                "t": { "k": "call", "f": { "k": "ref", "id": "m#f@0" }, "a": [{ "k": "bin", "op": "-", "a": n, "b": { "k": "lit", "v": 1 } }] },
                "e": { "k": "lit", "v": "deep" } } }]
        } } }
    });
    let text = p.to_string();
    let depth = |d: u32| {
        let text = text.clone();
        std::thread::Builder::new()
            .stack_size(2 << 20)
            .spawn(move || {
                Logic::from_json(&text).unwrap().render(
                    "f",
                    &[json!(d)],
                    &Host {
                        env: json!({}),
                        now: 0.0,
                    },
                )
            })
            .unwrap()
            .join()
            .unwrap()
    };
    let mut ok = 0;
    while ok < 5000 && depth(ok + 10).is_ok() {
        ok += 10;
    }
    assert!(ok >= 200, "only {ok} nested calls fit");
}

#[test]
fn a_pattern_from_data_never_reaches_the_backtracking_engine() {
    let new_re = json!({ "k": "new", "f": { "k": "global", "n": "RegExp" }, "a": [{ "k": "var", "n": "x" }] });
    let err = run(new_re, json!("(?=(a+)+)b")).unwrap_err();
    assert!(
        err.contains("not translatable yet") && err.contains("lookaround"),
        "{err}"
    );
    // The same pattern written in the program's code runs, with JavaScript's semantics.
    let literal = json!({ "k": "call", "f": { "k": "get", "o": { "k": "regex", "src": "a(?=b)", "flags": "" }, "p": { "k": "lit", "v": "test" } }, "a": [{ "k": "var", "n": "x" }] });
    let text = json!({ "k": "tpl", "parts": ["", literal, ""] });
    assert_eq!(run(text, json!("ab")).unwrap(), "true");
}

#[test]
fn racing_no_promises_ends_the_render_instead_of_spinning() {
    let race = json!({ "k": "call", "f": { "k": "get", "o": { "k": "global", "n": "Promise" }, "p": { "k": "lit", "v": "race" } }, "a": [{ "k": "arr", "items": [] }] });
    // A promise that never settles: the render reports it rather than waiting forever.
    assert!(run(race, json!(null)).is_err());
}

#[test]
fn a_world_keeps_module_state_and_frees_what_each_render_leaves_behind() {
    // let n = 0; function f() { n = n + 1; const a = {}; a.self = a; const g = () => g; return `${n}`; }
    let n = json!({ "k": "ref", "id": "m#n@0" });
    let p = json!({
        "version": 1,
        "entries": { "f": "m#f@1" },
        "globals": {
            "m#n@0": { "init": { "k": "lit", "v": 0 } },
            "m#f@1": { "fn": { "params": [], "body": [
                { "k": "expr", "v": { "k": "assign", "op": "=", "t": n, "v": { "k": "bin", "op": "+", "a": n, "b": { "k": "lit", "v": 1 } } } },
                { "k": "let", "pat": { "k": "id", "n": "a" }, "v": { "k": "obj", "props": [] } },
                { "k": "expr", "v": { "k": "assign", "op": "=", "t": { "k": "get", "o": { "k": "var", "n": "a" }, "p": { "k": "lit", "v": "self" } }, "v": { "k": "var", "n": "a" } } },
                { "k": "let", "pat": { "k": "id", "n": "g" }, "v": { "k": "fn", "fn": { "params": [], "body": [{ "k": "ret", "v": { "k": "var", "n": "g" } }], "arrow": true } } },
                { "k": "ret", "v": { "k": "tpl", "parts": ["", n, ""] } }
            ] } }
        }
    });
    let logic = Logic::from_json(&p.to_string()).unwrap();
    let world = logic.world(&json!({}));
    for i in 1..=50 {
        assert_eq!(world.render("f", &[], 0.0).unwrap(), i.to_string());
    }
    world.collect();
    // The root scope and global object stay; fifty renders' cycles do not.
    assert!(world.heap_size() < 10, "{} objects and scopes left", world.heap_size());
    // A world that rests frees them too, however few there are, and renders on from the same state.
    for i in 51..=55 {
        assert_eq!(world.render("f", &[], 0.0).unwrap(), i.to_string());
    }
    world.rest();
    assert!(world.heap_size() < 10, "{} objects and scopes left", world.heap_size());
    assert_eq!(world.render("f", &[], 0.0).unwrap(), "56");
}

#[test]
fn what_reference_counting_frees_leaves_the_heap_at_once() {
    // function f(x) { return { inner: { n: x.n } }.inner.n; }
    let x = json!({ "k": "var", "n": "x" });
    let get = |o: Value, p: &str| json!({ "k": "get", "o": o, "p": { "k": "lit", "v": p } });
    let obj = |key: &str, v: Value| json!({ "k": "obj", "props": [{ "k": "prop", "key": { "k": "lit", "v": key }, "v": v }] });
    let logic = program(get(get(obj("inner", obj("n", get(x, "n"))), "inner"), "n"));
    let world = logic.world(&json!({}));
    world.render("f", &[json!({ "n": 1 })], 0.0).unwrap();
    let size = world.heap_size();
    for i in 0..200 {
        assert_eq!(world.render("f", &[json!({ "n": i })], 0.0).unwrap(), i.to_string());
    }
    // No collection ran: the objects each render made and dropped are not counted, so the heap has not grown.
    assert_eq!(world.heap_size(), size);
}

#[test]
fn a_kept_value_is_placed_into_an_argument_and_survives_collection() {
    // function f(x) { return x.words.hello + " " + x.name; }
    let x = json!({ "k": "var", "n": "x" });
    let get = |o: Value, p: &str| json!({ "k": "get", "o": o, "p": { "k": "lit", "v": p } });
    let body = json!({ "k": "bin", "op": "+",
        "a": { "k": "bin", "op": "+", "a": get(get(x.clone(), "words"), "hello"), "b": { "k": "lit", "v": " " } },
        "b": get(x.clone(), "name") });
    let logic = program(body);
    let world = logic.world(&json!({}));
    let place = || {
        vec![lyite::logic::Place {
            arg: 0,
            key: "words".into(),
            name: "dict".into(),
        }]
    };
    let missing = world.render_with("f", &[json!({ "name": "Ana" })], &place(), 0.0);
    assert!(matches!(missing, Err(lyite::logic::Unrendered::NotKept(n)) if n == "dict"));
    world.keep("dict", &json!({ "hello": "Hi" }));
    for _ in 0..3 {
        let html = world.render_with("f", &[json!({ "name": "Ana" })], &place(), 0.0);
        assert!(matches!(html, Ok(ref s) if s == "Hi Ana"));
        world.collect();
    }
}

#[test]
fn kept_values_past_the_limit_forget_the_one_used_longest_ago_but_not_one_the_latest_render_named() {
    // function f(x) { return x.words.hello; }
    let x = json!({ "k": "var", "n": "x" });
    let get = |o: Value, p: &str| json!({ "k": "get", "o": o, "p": { "k": "lit", "v": p } });
    let logic = program(get(get(x, "words"), "hello"));
    let world = logic.world(&json!({}));
    let render = |name: &str| {
        let place = vec![lyite::logic::Place {
            arg: 0,
            key: "words".into(),
            name: name.into(),
        }];
        world.render_with("f", &[json!({})], &place, 0.0)
    };
    let words = |hello: &str| json!({ "hello": hello, "padding": "x".repeat(80) });
    // Room for two of them.
    world.limit_kept(250);
    world.keep("en", &words("Hi"));
    world.keep("de", &words("Hallo"));
    assert!(matches!(render("en"), Ok(ref s) if s == "Hi"));
    assert!(matches!(render("de"), Ok(ref s) if s == "Hallo"));
    assert!(matches!(render("en"), Ok(ref s) if s == "Hi"));
    // "de" was used longest ago, and the latest render named "en".
    world.keep("fr", &words("Salut"));
    assert!(matches!(render("en"), Ok(ref s) if s == "Hi"));
    assert!(matches!(render("fr"), Ok(ref s) if s == "Salut"));
    assert!(matches!(render("de"), Err(lyite::logic::Unrendered::NotKept(n)) if n == "de"));
    // A value larger than the limit is kept while a render needs it: the latest render named "de".
    world.limit_kept(10);
    world.keep("de", &words("Hallo"));
    assert!(matches!(render("de"), Ok(ref s) if s == "Hallo"));
    assert!(matches!(render("fr"), Err(lyite::logic::Unrendered::NotKept(n)) if n == "fr"));
    // A render that names two values, neither kept, finds both once they are stored again, though together they
    // pass the limit; a render that names none (a document around a page) does not change that.
    let both = vec![
        lyite::logic::Place {
            arg: 0,
            key: "words".into(),
            name: "a".into(),
        },
        lyite::logic::Place {
            arg: 0,
            key: "more".into(),
            name: "b".into(),
        },
    ];
    assert!(
        matches!(world.render_with("f", &[json!({})], &both, 0.0), Err(lyite::logic::Unrendered::NotKept(n)) if n == "a")
    );
    assert!(world.render_with("f", &[json!({})], &[], 0.0).is_err());
    world.keep("a", &words("A"));
    world.keep("b", &words("B"));
    assert!(matches!(world.render_with("f", &[json!({})], &both, 0.0), Ok(ref s) if s == "A"));
    // Values stored one after another with no render between them are still at most 16, whatever the limit.
    world.limit_kept(usize::MAX);
    for i in 0..20 {
        world.keep(&format!("v{i}"), &words(&i.to_string()));
    }
    // The two the latest render named stay, and the 14 stored last.
    assert!(matches!(render("v5"), Err(lyite::logic::Unrendered::NotKept(n)) if n == "v5"));
    assert!(matches!(render("v6"), Ok(ref s) if s == "6"));
    assert!(matches!(render("v19"), Ok(ref s) if s == "19"));
    assert!(matches!(render("a"), Ok(ref s) if s == "A"));
}

#[test]
fn a_weak_map_keeps_an_entry_only_while_its_key_is_reachable() {
    // const cache = new WeakMap(); const keep = {};
    // function f() { cache.set({}, { n: 1 }); if (!cache.has(keep)) cache.set(keep, { n: 7 }); return `${cache.get(keep).n}`; }
    let cache = json!({ "k": "ref", "id": "m#cache@0" });
    let keep = json!({ "k": "ref", "id": "m#keep@1" });
    let call = |o: &Value, m: &str, a: Value| json!({ "k": "call", "f": { "k": "get", "o": o, "p": { "k": "lit", "v": m } }, "a": a });
    let entry = |n: i64| json!({ "k": "obj", "props": [{ "k": "prop", "key": { "k": "lit", "v": "n" }, "v": { "k": "lit", "v": n } }] });
    let p = json!({
        "version": 1,
        "entries": { "f": "m#f@2" },
        "globals": {
            "m#cache@0": { "init": { "k": "new", "f": { "k": "global", "n": "WeakMap" }, "a": [] } },
            "m#keep@1": { "init": { "k": "obj", "props": [] } },
            "m#f@2": { "fn": { "params": [], "body": [
                { "k": "expr", "v": call(&cache, "set", json!([{ "k": "obj", "props": [] }, entry(1)])) },
                { "k": "if", "c": { "k": "un", "op": "!", "a": call(&cache, "has", json!([keep])) },
                  "t": [{ "k": "expr", "v": call(&cache, "set", json!([keep, entry(7)])) }], "e": [] },
                { "k": "ret", "v": { "k": "tpl", "parts": ["", { "k": "get", "o": call(&cache, "get", json!([keep])), "p": { "k": "lit", "v": "n" } }, ""] } }
            ] } }
        }
    });
    let logic = Logic::from_json(&p.to_string()).unwrap();
    let world = logic.world(&json!({}));
    // What one render leaves: the module's values and the built-in objects it read.
    assert_eq!(world.render("f", &[], 0.0).unwrap(), "7");
    world.collect();
    let kept = world.heap_size();
    for _ in 0..50 {
        assert_eq!(world.render("f", &[], 0.0).unwrap(), "7");
    }
    world.collect();
    // The entry under a key the module keeps stays; fifty entries under keys nothing else holds do not.
    assert_eq!(world.render("f", &[], 0.0).unwrap(), "7");
    world.collect();
    assert!(
        world.heap_size() <= kept + 2,
        "{} objects and scopes left, {kept} after one render",
        world.heap_size()
    );
}

#[test]
fn data_in_a_file_is_read_beside_the_program_and_named_when_missing() {
    let dir = std::env::temp_dir().join(format!("lyite-data-{}", std::process::id()));
    std::fs::create_dir_all(dir.join("p.data")).unwrap();
    let p = json!({
        "version": 1,
        "entries": { "f": "m#f@0" },
        "globals": { "m#f@0": { "fn": {
            "params": [{ "pat": { "k": "id", "n": "x" } }],
            "body": [{ "k": "ret", "v": { "k": "get", "o": { "k": "lit", "file": "p.data/0.json" }, "p": { "k": "var", "n": "x" } } }]
        } } }
    });
    std::fs::write(dir.join("p.json"), p.to_string()).unwrap();
    std::fs::write(dir.join("p.data/0.json"), r#"{"a":"from the file"}"#).unwrap();
    let host = Host {
        env: json!({}),
        now: 0.0,
    };
    let out = Logic::from_file(dir.join("p.json"))
        .unwrap()
        .render("f", &[json!("a")], &host);
    assert_eq!(out.unwrap(), "from the file");
    // Loaded from text, the program has no directory to read the file from, and says so.
    let err = Logic::from_json(&p.to_string())
        .unwrap()
        .render("f", &[json!("a")], &host)
        .unwrap_err();
    assert!(err.contains("p.data/0.json"), "{err}");
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn a_file_url_keeps_its_empty_host_and_resolves_relative_paths() {
    let url = json!({ "k": "get", "o": { "k": "new", "f": { "k": "global", "n": "URL" }, "a": [{ "k": "var", "n": "x" }, { "k": "lit", "v": "file:///pkg/ui/entry.mjs" }] }, "p": { "k": "lit", "v": "href" } });
    assert_eq!(
        run(url.clone(), json!("./i18n/0-bg.json")).unwrap(),
        "file:///pkg/ui/i18n/0-bg.json"
    );
    assert_eq!(run(url, json!("../../x.json")).unwrap(), "file:///x.json");
}

#[test]
fn read_file_sync_reads_only_the_files_shipped_with_the_program() {
    let dir = std::env::temp_dir().join(format!("lyite-files-{}", std::process::id()));
    std::fs::create_dir_all(dir.join("p.data/files/m")).unwrap();
    std::fs::write(dir.join("p.data/files/m/a.json"), "shipped").unwrap();
    std::fs::write(dir.join("secret.txt"), "not shipped").unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(dir.join("secret.txt"), dir.join("p.data/files/m/link.json")).unwrap();
    let read = json!({ "k": "call", "f": { "k": "host", "n": "node:fs#readFileSync" }, "a": [{ "k": "var", "n": "x" }, { "k": "lit", "v": "utf8" }] });
    let p = json!({
        "version": 1, "filesDir": "p.data/files",
        "entries": { "f": "m#f@0" },
        "globals": { "m#f@0": { "fn": { "params": [{ "pat": { "k": "id", "n": "x" } }], "body": [{ "k": "ret", "v": read }] } } }
    });
    std::fs::write(dir.join("p.json"), p.to_string()).unwrap();
    let logic = Logic::from_file(dir.join("p.json")).unwrap();
    let host = Host {
        env: json!({}),
        now: 0.0,
    };
    assert_eq!(
        logic.render("f", &[json!("file:///m/a.json")], &host).unwrap(),
        "shipped"
    );
    for outside in [
        "file:///../secret.txt",
        "file:///m/../../secret.txt",
        "/etc/passwd",
        "file:///m/missing.json",
        "file:///m/link.json",
        "file:///C:/m/a.json",
    ] {
        let err = logic.render("f", &[json!(outside)], &host).unwrap_err();
        assert!(!err.contains("not shipped"), "{outside}: {err}");
    }
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn calling_something_that_is_not_a_function_names_it() {
    let call = json!({ "k": "call", "f": { "k": "get", "o": { "k": "var", "n": "x" }, "p": { "k": "lit", "v": "nope" } }, "a": [] });
    let err = run(call, json!({ "a": 1 })).unwrap_err();
    assert!(err.contains("x.nope is not a function"), "{err}");
}

#[test]
fn reaching_untranslated_code_fails_the_render_even_inside_a_catch() {
    let guarded = json!({ "k": "call", "a": [], "f": { "k": "fn", "fn": { "params": [], "arrow": true, "body": [{
        "k": "try",
        "body": [{ "k": "ret", "v": { "k": "untranslated", "what": "lib.js:3 something new" } }],
        "param": null,
        "handler": [{ "k": "ret", "v": { "k": "lit", "v": "caught" } }],
        "fin": null
    }] } } });
    let err = run(guarded, json!(null)).unwrap_err();
    assert_eq!(err, "not translatable yet: lib.js:3 something new");
}

#[test]
fn a_declaration_is_read_from_the_program_file_only_when_it_is_used() {
    let dir = std::env::temp_dir().join(format!("lyite-lazy-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    // `m#unused@0` is not a declaration the interpreter could make ready: reading it would fail the render.
    let p = json!({
        "version": 1,
        "entries": { "f": "m#f@0" },
        "globals": {
            "m#f@0": { "fn": {
                "params": [{ "pat": { "k": "id", "n": "x" } }],
                "body": [{ "k": "ret", "v": { "k": "call", "f": { "k": "ref", "id": "m#twice@0" }, "a": [{ "k": "var", "n": "x" }] } }]
            } },
            "m#twice@0": { "fn": {
                "params": [{ "pat": { "k": "id", "n": "y" } }],
                "body": [{ "k": "ret", "v": { "k": "bin", "op": "+", "a": { "k": "var", "n": "y" }, "b": { "k": "var", "n": "y" } } }]
            } },
            "m#unused@0": { "fn": { "params": "not a list" } }
        }
    });
    std::fs::write(dir.join("p.json"), p.to_string()).unwrap();
    let host = Host {
        env: json!({}),
        now: 0.0,
    };
    let logic = Logic::from_file(dir.join("p.json")).unwrap();
    assert_eq!(logic.render("f", &[json!("ab")], &host).unwrap(), "abab");
    assert_eq!(logic.render("f", &[json!("c")], &host).unwrap(), "cc");
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn emotion_hash_runs_natively_with_the_library_s_results() {
    // As `@emotion/hash` 0.9 answers them: empty, every remainder of four, non-Latin text and a surrogate pair.
    let cases = [
        ("", "0"),
        ("a", "acqbnw"),
        ("ab", "10sn731"),
        ("abc", "1pgwlfu"),
        ("abcd", "rsjkja"),
        ("abcde", "1fj65kk"),
        ("Здравей, свят", "1mrt5hy"),
        ("emoji 😀🎉 mixed", "1x0rg1q"),
        ("display:flex;padding:4px 12px;color:var(--colors-gray-500);", "1szr8tk"),
    ];
    for (text, hash) in cases {
        assert_eq!(
            run(global_call("@emotion/hash"), json!(text)).unwrap(),
            hash,
            "{text:?}"
        );
    }
}

/// A program the compiler made from JavaScript: `json` is its output, kept as it was written.
fn compiled(json: &str) -> Logic {
    Logic::from_json(json).unwrap()
}

#[test]
fn a_generator_stopped_between_renders_keeps_what_its_frames_hold_through_a_collection() {
    // function* g() {
    //   for (const x of [{ v: 1 }, { v: 2 }]) { const o = { a: { v: 10 }, b: yield x.v }; yield o.a.v + o.b; }
    //   const pair = [{ k: 'left' }, yield 'mid'];
    //   yield pair[0].k + pair[1];
    //   yield ((a, b) => a.k + b)({ k: 'arg' }, yield 'mid2');
    //   try { return { r: 'ret' }; } finally { yield 'fin'; }
    // }
    // const it = g();
    // export function f(x) { const r = it.next(x); const garbage = { r }; garbage.self = garbage;
    //   return JSON.stringify(r.done ? r.value.r : r.value); }
    let logic = compiled(TEMPS);
    let world = logic.world(&json!({}));
    let steps = [
        (json!(null), "1"),
        (json!(5), "15"),
        (json!(null), "2"),
        (json!(7), "17"),
        (json!(null), "\"mid\""),
        (json!("R"), "\"leftR\""),
        (json!(null), "\"mid2\""),
        (json!("S"), "\"argS\""),
        (json!(null), "\"fin\""),
        (json!(null), "\"ret\""),
    ];
    // Each step stops the body with something only its frames hold: the array a `for...of` reads, an object
    // literal half made, an array literal's first item, a call's first argument, what a `finally` returns after.
    for (arg, expected) in steps {
        world.collect();
        assert_eq!(world.render("f", &[arg], 0.0).unwrap(), expected);
    }
}

#[test]
fn a_generator_that_never_finishes_does_not_stop_collection() {
    // function* ids() { let n = 0; while (true) { const tag = { n }; yield `${tag.n}`; n = tag.n + 1; } }
    // const seq = ids();
    // export function f() { const id = seq.next().value; const a = { id }; a.self = a; const g = () => g; return id; }
    let logic = compiled(FOREVER);
    let world = logic.world(&json!({}));
    assert_eq!(world.render("f", &[], 0.0).unwrap(), "0");
    world.collect();
    let kept = world.heap_size();
    for i in 1..=2000 {
        assert_eq!(world.render("f", &[], 0.0).unwrap(), i.to_string());
        if i % 100 == 0 {
            world.collect();
            // The generator's scope and what its stopped body holds stay; two thousand renders' cycles do not.
            assert!(
                world.heap_size() <= kept + 4,
                "{} objects and scopes left after {i} renders, {kept} after one",
                world.heap_size()
            );
        }
    }
}

const TEMPS: &str = r#"{"version":1,"entries":{"f":"app.mjs#f@336"},"globals":{"app.mjs#f@336":{"fn":{"params":[{"pat":{"k":"id","n":"x"},"rest":false}],"body":[{"k":"let","pat":{"k":"id","n":"r"},"v":{"k":"call","f":{"k":"get","o":{"k":"ref","id":"app.mjs#it@326"},"p":{"k":"lit","v":"next"},"opt":false,"chain":false},"a":[{"k":"var","n":"x"}],"opt":false,"chain":false}},{"k":"let","pat":{"k":"id","n":"garbage"},"v":{"k":"obj","props":[{"k":"prop","key":{"k":"lit","v":"r"},"v":{"k":"var","n":"r"}}]}},{"k":"expr","v":{"k":"assign","op":"=","t":{"k":"get","o":{"k":"var","n":"garbage"},"p":{"k":"lit","v":"self"},"opt":false,"chain":false},"v":{"k":"var","n":"garbage"}}},{"k":"ret","v":{"k":"call","f":{"k":"get","o":{"k":"global","n":"JSON"},"p":{"k":"lit","v":"stringify"},"opt":false,"chain":false},"a":[{"k":"cond","c":{"k":"get","o":{"k":"var","n":"r"},"p":{"k":"lit","v":"done"},"opt":false,"chain":false},"t":{"k":"get","o":{"k":"get","o":{"k":"var","n":"r"},"p":{"k":"lit","v":"value"},"opt":false,"chain":false},"p":{"k":"lit","v":"r"},"opt":false,"chain":false},"e":{"k":"get","o":{"k":"var","n":"r"},"p":{"k":"lit","v":"value"},"opt":false,"chain":false}}],"opt":false,"chain":false}}],"arrow":false,"name":"f"}},"app.mjs#it@326":{"init":{"k":"call","f":{"k":"ref","id":"app.mjs#g@0"},"a":[],"opt":false,"chain":false}},"app.mjs#g@0":{"fn":{"params":[],"body":[{"k":"for-of","pat":{"k":"id","n":"x"},"of":{"k":"arr","items":[{"k":"obj","props":[{"k":"prop","key":{"k":"lit","v":"v"},"v":{"k":"lit","v":1}}]},{"k":"obj","props":[{"k":"prop","key":{"k":"lit","v":"v"},"v":{"k":"lit","v":2}}]}]},"body":[{"k":"let","pat":{"k":"id","n":"o"},"v":{"k":"obj","props":[{"k":"prop","key":{"k":"lit","v":"a"},"v":{"k":"obj","props":[{"k":"prop","key":{"k":"lit","v":"v"},"v":{"k":"lit","v":10}}]}},{"k":"prop","key":{"k":"lit","v":"b"},"v":{"k":"yield","v":{"k":"get","o":{"k":"var","n":"x"},"p":{"k":"lit","v":"v"},"opt":false,"chain":false}}}]}},{"k":"expr","v":{"k":"yield","v":{"k":"bin","op":"+","a":{"k":"get","o":{"k":"get","o":{"k":"var","n":"o"},"p":{"k":"lit","v":"a"},"opt":false,"chain":false},"p":{"k":"lit","v":"v"},"opt":false,"chain":false},"b":{"k":"get","o":{"k":"var","n":"o"},"p":{"k":"lit","v":"b"},"opt":false,"chain":false}}}}]},{"k":"let","pat":{"k":"id","n":"pair"},"v":{"k":"arr","items":[{"k":"obj","props":[{"k":"prop","key":{"k":"lit","v":"k"},"v":{"k":"lit","v":"left"}}]},{"k":"yield","v":{"k":"lit","v":"mid"}}]}},{"k":"expr","v":{"k":"yield","v":{"k":"bin","op":"+","a":{"k":"get","o":{"k":"get","o":{"k":"var","n":"pair"},"p":{"k":"lit","v":0},"opt":false,"chain":false},"p":{"k":"lit","v":"k"},"opt":false,"chain":false},"b":{"k":"get","o":{"k":"var","n":"pair"},"p":{"k":"lit","v":1},"opt":false,"chain":false}}}},{"k":"expr","v":{"k":"yield","v":{"k":"call","f":{"k":"fn","fn":{"params":[{"pat":{"k":"id","n":"a"},"rest":false},{"pat":{"k":"id","n":"b"},"rest":false}],"body":[{"k":"ret","v":{"k":"bin","op":"+","a":{"k":"get","o":{"k":"var","n":"a"},"p":{"k":"lit","v":"k"},"opt":false,"chain":false},"b":{"k":"var","n":"b"}}}],"arrow":true}},"a":[{"k":"obj","props":[{"k":"prop","key":{"k":"lit","v":"k"},"v":{"k":"lit","v":"arg"}}]},{"k":"yield","v":{"k":"lit","v":"mid2"}}],"opt":false,"chain":false}}},{"k":"try","body":[{"k":"ret","v":{"k":"obj","props":[{"k":"prop","key":{"k":"lit","v":"r"},"v":{"k":"lit","v":"ret"}}]}}],"fin":[{"k":"expr","v":{"k":"yield","v":{"k":"lit","v":"fin"}}}]}],"arrow":false,"gen":true,"name":"g"}}},"modules":{},"inits":{},"effects":{"app.mjs":[]},"boot":{"f":[]},"problems":[]}"#;

const FOREVER: &str = r#"{"version":1,"entries":{"f":"app.mjs#f@119"},"globals":{"app.mjs#f@119":{"fn":{"params":[],"body":[{"k":"let","pat":{"k":"id","n":"id"},"v":{"k":"get","o":{"k":"call","f":{"k":"get","o":{"k":"ref","id":"app.mjs#seq@106"},"p":{"k":"lit","v":"next"},"opt":false,"chain":false},"a":[],"opt":false,"chain":false},"p":{"k":"lit","v":"value"},"opt":false,"chain":false}},{"k":"let","pat":{"k":"id","n":"a"},"v":{"k":"obj","props":[{"k":"prop","key":{"k":"lit","v":"id"},"v":{"k":"var","n":"id"}}]}},{"k":"expr","v":{"k":"assign","op":"=","t":{"k":"get","o":{"k":"var","n":"a"},"p":{"k":"lit","v":"self"},"opt":false,"chain":false},"v":{"k":"var","n":"a"}}},{"k":"let","pat":{"k":"id","n":"g"},"v":{"k":"fn","fn":{"params":[],"body":[{"k":"ret","v":{"k":"var","n":"g"}}],"arrow":true,"name":"g"}}},{"k":"ret","v":{"k":"var","n":"id"}}],"arrow":false,"name":"f"}},"app.mjs#seq@106":{"init":{"k":"call","f":{"k":"ref","id":"app.mjs#ids@0"},"a":[],"opt":false,"chain":false}},"app.mjs#ids@0":{"fn":{"params":[],"body":[{"k":"let","pat":{"k":"id","n":"n"},"v":{"k":"lit","v":0}},{"k":"while","c":{"k":"lit","v":true},"body":[{"k":"let","pat":{"k":"id","n":"tag"},"v":{"k":"obj","props":[{"k":"prop","key":{"k":"lit","v":"n"},"v":{"k":"var","n":"n"}}]}},{"k":"expr","v":{"k":"yield","v":{"k":"tpl","parts":["",{"k":"get","o":{"k":"var","n":"tag"},"p":{"k":"lit","v":"n"},"opt":false,"chain":false},""]}}},{"k":"expr","v":{"k":"assign","op":"=","t":{"k":"var","n":"n"},"v":{"k":"bin","op":"+","a":{"k":"get","o":{"k":"var","n":"tag"},"p":{"k":"lit","v":"n"},"opt":false,"chain":false},"b":{"k":"lit","v":1}}}}]}],"arrow":false,"gen":true,"name":"ids"}}},"modules":{},"inits":{},"effects":{"app.mjs":[]},"boot":{"f":[]},"problems":[]}"#;

#[test]
fn a_sealed_world_keeps_what_its_sealed_values_are_given_later() {
    // const list = []; function f() { list.push({ n: list.length }); return `${list[list.length - 1].n}`; }
    let list = json!({ "k": "ref", "id": "m#list@0" });
    let get = |o: &Value, p: Value| json!({ "k": "get", "o": o, "p": p });
    let length = get(&list, json!({ "k": "lit", "v": "length" }));
    let item = json!({ "k": "obj", "props": [{ "k": "prop", "key": { "k": "lit", "v": "n" }, "v": length }] });
    let last = get(
        &list,
        json!({ "k": "bin", "op": "-", "a": length, "b": { "k": "lit", "v": 1 } }),
    );
    let p = json!({
        "version": 1,
        "entries": { "f": "m#f@1" },
        "globals": {
            "m#list@0": { "init": { "k": "arr", "items": [] } },
            "m#f@1": { "fn": { "params": [], "body": [
                { "k": "expr", "v": { "k": "call", "f": get(&list, json!({ "k": "lit", "v": "push" })), "a": [item] } },
                { "k": "ret", "v": { "k": "tpl", "parts": ["", get(&last, json!({ "k": "lit", "v": "n" })), ""] } }
            ] } }
        }
    });
    let logic = Logic::from_json(&p.to_string()).unwrap();
    let world = logic.world(&json!({}));
    assert_eq!(world.render("f", &[], 0.0).unwrap(), "0");
    world.collect();
    assert!(world.seal() > 0, "the module's values are sealed");
    // What a render puts into a sealed array is reachable only through it, and every collection must keep it.
    for i in 1..=30 {
        assert_eq!(world.render("f", &[], 0.0).unwrap(), i.to_string());
        world.collect();
    }
}

#[test]
fn a_kept_value_replaced_after_sealing_is_the_one_read() {
    // function f(x) { return x.words.hello; }
    let x = json!({ "k": "var", "n": "x" });
    let get = |o: Value, p: &str| json!({ "k": "get", "o": o, "p": { "k": "lit", "v": p } });
    let logic = program(get(get(x, "words"), "hello"));
    let world = logic.world(&json!({}));
    let place = || {
        vec![lyite::logic::Place {
            arg: 0,
            key: "words".into(),
            name: "dict".into(),
        }]
    };
    world.keep("dict", &json!({ "hello": "Hi" }));
    assert_eq!(
        world.render_with("f", &[json!({})], &place(), 0.0).ok().as_deref(),
        Some("Hi")
    );
    world.collect_if_grown();
    world.keep("dict", &json!({ "hello": "Hello" }));
    for _ in 0..3 {
        assert_eq!(
            world.render_with("f", &[json!({})], &place(), 0.0).ok().as_deref(),
            Some("Hello")
        );
        world.collect();
    }
}

#[test]
fn a_second_world_runs_a_module_top_level_again_after_the_first_let_its_statements_go() {
    // const seen = [], box = {};  seen.push({ a: [1] }); box.f = () => "fx";   (the module's top level)
    // function f() { return JSON.stringify([seen, box.f()]); }
    let seen = json!({ "k": "ref", "id": "m#seen@0" });
    let bx = json!({ "k": "ref", "id": "m#box@1" });
    let p = json!({
        "version": 1,
        "entries": { "f": "m#f@2" },
        "globals": {
            "m#seen@0": { "init": { "k": "arr", "items": [] } },
            "m#box@1": { "init": { "k": "obj", "props": [] } },
            "m#f@2": { "fn": { "params": [], "body": [
                { "k": "ret", "v": { "k": "call",
                    "f": { "k": "get", "o": { "k": "global", "n": "JSON" }, "p": { "k": "lit", "v": "stringify" } },
                    "a": [{ "k": "arr", "items": [seen,
                        { "k": "call", "f": { "k": "get", "o": bx, "p": { "k": "lit", "v": "f" } }, "a": [] }] }] } }
            ] } }
        },
        "modules": {},
        "inits": {},
        "effects": { "m": [
            { "k": "call", "f": { "k": "get", "o": seen, "p": { "k": "lit", "v": "push" } },
                "a": [{ "k": "lit", "v": { "a": [1] } }] },
            { "k": "assign", "op": "=", "t": { "k": "get", "o": bx, "p": { "k": "lit", "v": "f" } },
                "v": { "k": "fn", "fn": { "params": [], "body": [{ "k": "ret", "v": { "k": "lit", "v": "fx" } }], "arrow": true } } }
        ] },
        "boot": { "f": ["m"] }
    });
    let logic = Logic::from_json(&p.to_string()).unwrap();
    for _ in 0..3 {
        let world = logic.world(&json!({}));
        for _ in 0..3 {
            assert_eq!(world.render("f", &[], 0.0).unwrap(), r#"[[{"a":[1]}],"fx"]"#);
        }
    }
}

#[test]
fn a_module_value_is_made_again_by_a_second_world_after_the_first_let_its_initialiser_go() {
    // const d = { list: [1, 2] }, t = <data kept as text>, n = d.list.length + 40;
    // function f() { return JSON.stringify([d, t, n]); }
    let d = json!({ "k": "ref", "id": "m#d@0" });
    let p = json!({
        "version": 1,
        "entries": { "f": "m#f@3" },
        "globals": {
            "m#d@0": { "init": { "k": "lit", "v": { "list": [1, 2] } } },
            "m#t@1": { "init": { "k": "lit", "j": "{\"text\":[3]}" } },
            "m#n@2": { "init": { "k": "bin", "op": "+",
                "a": { "k": "get", "o": { "k": "get", "o": d, "p": { "k": "lit", "v": "list" } }, "p": { "k": "lit", "v": "length" } },
                "b": { "k": "lit", "v": 40 } } },
            "m#f@3": { "fn": { "params": [], "body": [
                { "k": "ret", "v": { "k": "call",
                    "f": { "k": "get", "o": { "k": "global", "n": "JSON" }, "p": { "k": "lit", "v": "stringify" } },
                    "a": [{ "k": "arr", "items": [d, { "k": "ref", "id": "m#t@1" }, { "k": "ref", "id": "m#n@2" }] }] } }
            ] } }
        }
    });
    let logic = Logic::from_json(&p.to_string()).unwrap();
    let want = r#"[{"list":[1,2]},{"text":[3]},42]"#;
    for _ in 0..3 {
        let world = logic.world(&json!({}));
        for _ in 0..3 {
            assert_eq!(world.render("f", &[], 0.0).unwrap(), want);
        }
    }
}

#[test]
fn a_program_is_added_to_the_prelude_it_is_built_against() {
    let dir = std::env::temp_dir().join(format!("lyite-add-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let word =
        json!({ "fn": { "params": [], "body": [{ "k": "ret", "v": { "k": "lit", "v": "from the prelude" } }] } });
    let hello = json!({ "fn": {
        "params": [{ "pat": { "k": "id", "n": "x" } }],
        "body": [{ "k": "ret", "v": { "k": "call", "f": { "k": "ref", "id": "p#word@0" }, "a": [] } }]
    } });
    let write = |name: &str, program: Value| std::fs::write(dir.join(name), program.to_string()).unwrap();
    write(
        "prelude.json",
        json!({ "version": 1, "entries": {}, "globals": { "p#word@0": word } }),
    );
    write(
        "app.json",
        json!({ "version": 1, "link": "prelude.json", "entries": { "hello": "a#hello@0" }, "globals": { "a#hello@0": hello } }),
    );
    write(
        "alone.json",
        json!({ "version": 1, "entries": { "hello": "o#hello@0" }, "globals": { "o#hello@0": hello } }),
    );
    let other = json!({ "fn": { "params": [], "body": [{ "k": "ret", "v": { "k": "lit", "v": "from another" } }] } });
    write(
        "clash.json",
        json!({ "version": 1, "link": "prelude.json", "entries": {}, "globals": { "p#word@0": other } }),
    );
    let host = Host {
        env: json!({}),
        now: 0.0,
    };
    let base = Logic::from_file(dir.join("prelude.json")).unwrap();
    let world = base.world(&json!({}));
    let alone = base.add(dir.join("alone.json")).unwrap_err();
    assert!(alone.contains("not built against a loaded program"), "{alone}");
    let clash = base.add(dir.join("clash.json")).unwrap_err();
    assert!(
        clash.contains("declares p#word@0, which a loaded program declares otherwise"),
        "{clash}"
    );
    base.add(dir.join("app.json")).unwrap();
    assert_eq!(base.entries(), vec!["hello".to_string()]);
    // A world made before the program was added runs it once it has grown to it, as a new one does.
    world.grow(&json!({}));
    assert_eq!(world.render("hello", &[json!(1)], 0.0).unwrap(), "from the prelude");
    assert_eq!(base.render("hello", &[json!(1)], &host).unwrap(), "from the prelude");
    let whole = Logic::from_file(dir.join("app.json")).unwrap();
    assert_eq!(whole.render("hello", &[json!(1)], &host).unwrap(), "from the prelude");
    std::fs::remove_dir_all(&dir).unwrap();
}

/// A program built against a prelude may translate a library file the prelude translated too: the same parts, but for
/// each program's own numbering of its source files. Added to the loaded prelude, it uses the loaded parts, and what
/// they hold, rather than its own copies.
#[test]
fn a_part_an_added_program_declares_as_the_prelude_does_is_the_preludes() {
    let dir = std::env::temp_dir().join(format!("lyite-add-same-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let count = |file: u32| json!({ "fn": { "params": [], "src": [file, 0, 9], "body": [{ "k": "ret", "v": { "k": "update", "op": "++", "prefix": true, "t": { "k": "ref", "id": "lib.js#n@0" } } }] } });
    let n = json!({ "init": { "k": "lit", "v": 0 } });
    let call = |id: &str| json!({ "fn": { "params": [], "body": [{ "k": "ret", "v": { "k": "call", "f": { "k": "ref", "id": id }, "a": [] } }] } });
    let write = |name: &str, program: Value| std::fs::write(dir.join(name), program.to_string()).unwrap();
    write(
        "prelude.json",
        json!({ "version": 1, "entries": { "count": "lib.js#count@0" }, "globals": { "lib.js#n@0": n, "lib.js#count@0": count(4) } }),
    );
    write(
        "app.json",
        json!({ "version": 1, "link": "prelude.json", "entries": { "again": "a#again@0" },
                "globals": { "lib.js#n@0": n, "lib.js#count@0": count(0), "a#again@0": call("lib.js#count@0") } }),
    );
    let base = Logic::from_file(dir.join("prelude.json")).unwrap();
    let world = base.world(&json!({}));
    assert_eq!(world.render("count", &[], 0.0).unwrap(), "1");
    base.add(dir.join("app.json")).unwrap();
    world.grow(&json!({}));
    // The count the prelude's part kept goes on: the program's copy of it, which would start again, is not used.
    assert_eq!(world.render("again", &[], 0.0).unwrap(), "2");
    assert_eq!(world.render("count", &[], 0.0).unwrap(), "3");
    // Loaded whole, the program runs as it is.
    let whole = Logic::from_file(dir.join("app.json")).unwrap();
    let world = whole.world(&json!({}));
    assert_eq!(world.render("again", &[], 0.0).unwrap(), "1");
    std::fs::remove_dir_all(&dir).unwrap();
}
