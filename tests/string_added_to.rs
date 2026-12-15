// `text += piece` adds to the text in place when nothing else holds it: what was read of it before stays as it was,
// positions in it are still right, and an error on the right side leaves it alone. The answers are Node's, for
// `tests/fixtures/grown/page.ts`.
use lyite::logic::Logic;
use serde_json::json;

#[test]
fn a_text_built_piece_by_piece_is_the_one_node_builds() {
    let logic = Logic::from_json(include_str!("fixtures/grown/program.json")).unwrap();
    let world = logic.world(&json!({}));
    for _ in 0..2 {
        assert_eq!(world.render("grown", &[], 0.0).unwrap(), "9 135179 875132802");
        assert_eq!(
            world.render("closed", &[], 0.0).unwrap(),
            "9 34603 507135304 true 7601 500 1885 474061450"
        );
        world.rest();
    }
}
