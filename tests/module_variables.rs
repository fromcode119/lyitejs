// A variable of a module is written where it is once it has its value: in every form an assignment has, from its own
// module and read in another, and again on the next page. The answers are Node's, for
// `tests/fixtures/module-variables/page.ts`.
use lyite::logic::Logic;
use serde_json::json;

#[test]
fn variables_of_a_module_hold_what_they_hold_in_node() {
    let logic = Logic::from_json(include_str!("fixtures/module-variables/program.json")).unwrap();
    let world = logic.world(&json!({}));
    for walked in [
        "7 2 3 3 500500 1000 789 6 11 500500 3 6 2/6",
        "500500 2 3 3 500503 2000 789 6 111 500503 3 10 4/10",
    ] {
        assert_eq!(world.render("walked", &[], 0.0).unwrap(), walked);
        assert_eq!(world.render("closed", &[], 0.0).unwrap(), "49  no number");
        world.rest();
    }
}
