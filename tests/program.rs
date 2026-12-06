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
    page.store(
        missing.part,
        missing.key.clone(),
        &serde_json::json!([{"t": "p", "p": {}, "c": ["stored"]}]),
    );
    assert!(page.render(&data).unwrap().contains("<p>stored</p>"));
}

#[test]
fn computed_outputs_are_capped() {
    let mut page = Page::load_with(&dir(), 2).unwrap();
    let tree = serde_json::json!(["x"]);
    for i in 0..5 {
        page.store(0, format!("[{i}]"), &tree);
    }
    // The page's own outputs were stored first, so they are the ones forgotten.
    assert!(page.render(&page.data).is_err());
}
