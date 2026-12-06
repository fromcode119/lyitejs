//! A page compiled by `compiler/` from the example app (`compiler/example`), against React's own output for the
//! same data, saved beside it. Regenerate both together when the example changes.
use lyite::program::Page;
use std::path::PathBuf;

fn dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/compiled-page")
}

fn read(file: &str) -> String {
    std::fs::read_to_string(dir().join(file)).unwrap()
}

#[test]
fn compiled_page_is_react_for_its_data_and_for_unseen_data() {
    let page = Page::load(&dir()).unwrap();
    assert_eq!(page.render(&page.data).unwrap(), read("react.html"));
    let other: serde_json::Value = serde_json::from_str(&read("other.json")).unwrap();
    assert_eq!(page.render(&other).unwrap(), read("react-other.html"));
    assert_eq!(page.meta["title"], "Notes from the garden");
}

#[test]
fn missing_computed_output_is_named_and_can_be_stored() {
    let mut page = Page::load(&dir()).unwrap();
    assert!(page.computed_parts() > 0);
    let mut data = page.data.clone();
    data["posts"][0]["summary"] = "Never published.".into();
    let missing = page.render(&data).unwrap_err();
    assert_eq!(missing.key, page.key(missing.part, &data));
    assert!(page.store(
        missing.part,
        missing.key.clone(),
        &serde_json::json!([{"t": "p", "p": {}, "c": ["stored"]}]),
    ));
    assert!(page.render(&data).unwrap().contains("<p>stored</p>"));
    // What the page was published with is not replaced.
    let published = page.key(0, &page.data.clone());
    assert!(!page.store(0, published, &serde_json::json!(["replaced"])));
    assert!(!page.render(&page.data).unwrap().contains("replaced"));
}

#[test]
fn stored_outputs_are_capped_and_published_ones_stay() {
    let mut page = Page::load_with(&dir(), 2).unwrap();
    let mut data = page.data.clone();
    for i in 0..5 {
        data["posts"][0]["summary"] = format!("text {i}").into();
        let key = page.key(0, &data);
        assert!(page.store(0, key, &serde_json::json!([format!("output {i}")])));
    }
    // The two newest stored outputs are kept, the older ones are forgotten.
    assert!(page.render(&data).unwrap().contains("output 4"));
    data["posts"][0]["summary"] = "text 0".into();
    assert!(page.render(&data).is_err());
    // The page's own outputs were never at risk.
    assert_eq!(page.render(&page.data).unwrap(), read("react.html"));
}

/// emotion writes a `<style data-emotion>` only where its key is first used. A computed part and a style with data
/// in it take part in that like the fixed ones: whichever comes first in the page is written, the rest are not.
#[test]
fn write_once_styles_are_settled_across_computed_parts_and_data() {
    let dir = std::env::temp_dir().join(format!("lyite-styles-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let style = |attr: serde_json::Value, css: serde_json::Value| serde_json::json!({"t": "style", "p": {"data-emotion": attr}, "c": [], "h": css});
    let program = serde_json::json!([
        {"r": 0},
        {"t": "div", "p": {}, "c": [style("css a1".into(), ".a1{color:red}".into()), {"t": "p", "p": {"className": "a1"}, "c": ["fixed"]}]},
        style(serde_json::json!({"$": ["css ", ["k"]]}), serde_json::json!({"$": [".", ["k"], "{}"]})),
        style("css b2".into(), ".b2{}".into()),
        style("css c3".into(), ".c3{}".into()),
        style("css c3".into(), ".c3{}".into()),
    ]);
    let computed = serde_json::json!([{"deps": [["n"]], "entries": [{"values": ["x"], "tree": [
        style("css a1".into(), ".a1{color:red}".into()),
        {"t": "span", "p": {"className": "a1"}, "c": ["computed"]}
    ]}]}]);
    std::fs::write(dir.join("program.json"), program.to_string()).unwrap();
    std::fs::write(dir.join("computed.json"), computed.to_string()).unwrap();
    std::fs::write(dir.join("data.json"), r#"{"n": "x", "k": "b2"}"#).unwrap();
    let page = Page::load(&dir).unwrap();
    assert_eq!(
        page.render(&page.data).unwrap(),
        concat!(
            r#"<style data-emotion="css a1">.a1{color:red}</style><span class="a1">computed</span>"#,
            r#"<div><p class="a1">fixed</p></div>"#,
            r#"<style data-emotion="css b2">.b2{}</style>"#,
            r#"<style data-emotion="css c3">.c3{}</style>"#,
        )
    );
    // With other data the style holding it is a different one, so the fixed one after it is written too.
    let other = serde_json::json!({"n": "x", "k": "z9"});
    assert!(page.render(&other).unwrap().ends_with(concat!(
        r#"<style data-emotion="css z9">.z9{}</style>"#,
        r#"<style data-emotion="css b2">.b2{}</style>"#,
        r#"<style data-emotion="css c3">.c3{}</style>"#,
    )));
    std::fs::remove_dir_all(&dir).unwrap();
}
