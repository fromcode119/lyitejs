// A `WeakMap` whose value was sealed with the world (it was there when the modules had been evaluated) and is given
// more afterwards: what was added is reached through it, so a collection keeps it whole.
use lyite::logic::Logic;
use serde_json::json;

// const entries = new WeakMap<object, Map<string, { parts: string[] }>>();
// const source = { name: "source" };
//
// /** One entry per key, kept in a map that hangs off `source`. */
// export function weak(key: string): string {
//   let found = entries.get(source);
//   if (!found) {
//     found = new Map();
//     entries.set(source, found);
//   }
//   let entry = found.get(key);
//   if (!entry) {
//     entry = { parts: [key] };
//     found.set(key, entry);
//   }
//   return `${found.size} ${entry.parts.join()}`;
// }
const WEAK: &str = r#"{"version":1,"entries":{"weak":"Page.ts#weak@174"},"globals":{"Page.ts#weak@174":{"fn":{"params":[{"pat":{"k":"id","n":"key"},"rest":false}],"body":[{"k":"let","pat":{"k":"id","n":"found"},"v":{"k":"call","f":{"k":"get","o":{"k":"ref","id":"Page.ts#entries@6"},"p":{"k":"lit","v":"get"},"opt":false,"chain":false},"a":[{"k":"ref","id":"Page.ts#source@79"}],"opt":false,"chain":false}},{"k":"if","c":{"k":"un","op":"!","a":{"k":"var","n":"found"}},"t":[{"k":"expr","v":{"k":"assign","op":"=","t":{"k":"var","n":"found"},"v":{"k":"new","f":{"k":"global","n":"Map"},"a":[]}}},{"k":"expr","v":{"k":"call","f":{"k":"get","o":{"k":"ref","id":"Page.ts#entries@6"},"p":{"k":"lit","v":"set"},"opt":false,"chain":false},"a":[{"k":"ref","id":"Page.ts#source@79"},{"k":"var","n":"found"}],"opt":false,"chain":false}}],"e":[]},{"k":"let","pat":{"k":"id","n":"entry"},"v":{"k":"call","f":{"k":"get","o":{"k":"var","n":"found"},"p":{"k":"lit","v":"get"},"opt":false,"chain":false},"a":[{"k":"var","n":"key"}],"opt":false,"chain":false}},{"k":"if","c":{"k":"un","op":"!","a":{"k":"var","n":"entry"}},"t":[{"k":"expr","v":{"k":"assign","op":"=","t":{"k":"var","n":"entry"},"v":{"k":"obj","props":[{"k":"prop","key":{"k":"lit","v":"parts"},"v":{"k":"arr","items":[{"k":"var","n":"key"}]}}]}}},{"k":"expr","v":{"k":"call","f":{"k":"get","o":{"k":"var","n":"found"},"p":{"k":"lit","v":"set"},"opt":false,"chain":false},"a":[{"k":"var","n":"key"},{"k":"var","n":"entry"}],"opt":false,"chain":false}}],"e":[]},{"k":"ret","v":{"k":"tpl","parts":["",{"k":"get","o":{"k":"var","n":"found"},"p":{"k":"lit","v":"size"},"opt":false,"chain":false}," ",{"k":"call","f":{"k":"get","o":{"k":"get","o":{"k":"var","n":"entry"},"p":{"k":"lit","v":"parts"},"opt":false,"chain":false},"p":{"k":"lit","v":"join"},"opt":false,"chain":false},"a":[],"opt":false,"chain":false},""]}}],"arrow":false,"src":[0,181,484],"name":"weak"}},"Page.ts#entries@6":{"init":{"k":"new","f":{"k":"global","n":"WeakMap"},"a":[]}},"Page.ts#source@79":{"init":{"k":"obj","props":[{"k":"prop","key":{"k":"lit","v":"name"},"v":{"k":"lit","v":"source"}}]}}},"modules":{},"inits":{},"effects":{"Page.ts":[]},"boot":{"weak":[]},"problems":[],"sources":[]}"#;

#[test]
fn what_is_added_to_a_sealed_value_of_a_weak_map_survives_collections() {
    let logic = Logic::from_json(WEAK).unwrap();
    let world = logic.world(&json!({}));
    let weak = |key: &str| world.render("weak", &[json!(key)], 0.0).unwrap();
    assert_eq!(weak("first"), "1 first");
    // Collects, and seals what is left: the map and its first entry.
    world.collect_if_grown();
    assert_eq!(weak("second"), "2 second");
    for _ in 0..3 {
        world.rest();
        world.collect();
        assert_eq!(weak("second"), "2 second");
        assert_eq!(weak("first"), "2 first");
    }
}
