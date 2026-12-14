// `process.env` is an object whatever the host gives: a world made with no environment (`null`, as a parent that
// was given none loads its program) reads an absent variable as `undefined` instead of failing on `null`, and a
// server that fills the world with its own values is read through that same object.
use lyite::logic::Logic;
use serde_json::json;

// export function f(): string {
//   return typeof process.env + " " + String(process.env.X);
// }
const READS_ENV: &str = r#"{"version":1,"entries":{"f":"app.ts#f@0"},"globals":{"app.ts#f@0":{"fn":{"params":[],"body":[{"k":"ret","v":{"k":"bin","op":"+","a":{"k":"bin","op":"+","a":{"k":"un","op":"typeof","a":{"k":"get","o":{"k":"host","n":"process"},"p":{"k":"lit","v":"env"},"opt":false,"chain":false}},"b":{"k":"lit","v":" "}},"b":{"k":"call","f":{"k":"global","n":"String"},"a":[{"k":"get","o":{"k":"get","o":{"k":"host","n":"process"},"p":{"k":"lit","v":"env"},"opt":false,"chain":false},"p":{"k":"lit","v":"X"},"opt":false,"chain":false}],"opt":false,"chain":false}}}],"arrow":false,"src":[0,7,90],"name":"f"}}},"modules":{},"inits":{},"effects":{"app.ts":[]},"boot":{"f":[]},"problems":[],"sources":[]}"#;

#[test]
fn a_world_given_no_environment_reads_an_empty_one() {
    let logic = Logic::from_json(READS_ENV).unwrap();
    let world = logic.world(&serde_json::Value::Null);
    assert_eq!(world.render("f", &[], 0.0).unwrap(), "object undefined");
    world.grow(&json!({"X": "set"}));
    assert_eq!(world.render("f", &[], 0.0).unwrap(), "object set");
}

#[test]
fn a_world_given_an_environment_reads_it() {
    let logic = Logic::from_json(READS_ENV).unwrap();
    let world = logic.world(&json!({"X": "given"}));
    assert_eq!(world.render("f", &[], 0.0).unwrap(), "object given");
}
