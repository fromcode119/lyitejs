use lyite::Renderer;
use serde_json::json;

fn fixture(name: &str, file: &str) -> String {
    std::fs::read_to_string(format!("{}/tests/fixtures/{name}/{file}", env!("CARGO_MANIFEST_DIR"))).unwrap()
}

#[test]
fn card_matches_react_render_to_string() {
    let renderer = Renderer::builder()
        .templates_dir(format!("{}/tests/fixtures/card", env!("CARGO_MANIFEST_DIR")))
        .unwrap()
        .build();
    let data: serde_json::Value = serde_json::from_str(&fixture("card", "data.json")).unwrap();
    assert_eq!(renderer.render("main.html", &data).unwrap(), fixture("card", "expected.html"));
}

#[test]
fn escapes_text_and_attributes_like_react() {
    let renderer = Renderer::builder().template("t", r#"<a title="{{ v }}">{{ v }}</a>"#).unwrap().build();
    let html = renderer.render("t", json!({ "v": r#"<b class="x">'&'</b>"# })).unwrap();
    let escaped = "&lt;b class=&quot;x&quot;&gt;&#x27;&amp;&#x27;&lt;/b&gt;";
    assert_eq!(html, format!(r#"<a title="{escaped}">{escaped}</a>"#));
}

#[test]
fn safe_values_are_not_escaped() {
    let renderer = Renderer::builder().template("t", "{{ v | safe }}").unwrap().build();
    assert_eq!(renderer.render("t", json!({ "v": "<i>x</i>" })).unwrap(), "<i>x</i>");
}

#[test]
fn missing_and_null_values_print_nothing() {
    let renderer = Renderer::builder().template("t", "[{{ none_here }}|{{ v }}]").unwrap().build();
    assert_eq!(renderer.render("t", json!({ "v": null })).unwrap(), "[|]");
}

#[test]
fn numbers_print_like_javascript() {
    let renderer = Renderer::builder().template("t", "{{ a }} {{ b }} {{ c }} {{ d }} {{ e }}").unwrap().build();
    let html = renderer.render("t", json!({ "a": 3.0, "b": 0.1, "c": 1e21, "d": 1.5e-7, "e": -42 })).unwrap();
    assert_eq!(html, "3 0.1 1e+21 1.5e-7 -42");
}

#[test]
fn indentation_and_line_breaks_are_not_markup() {
    let renderer = Renderer::builder().template("t", "<ul>\n    <li>a</li>\n    <li>b c</li>\n</ul>\n").unwrap().build();
    assert_eq!(renderer.render("t", json!({})).unwrap(), "<ul><li>a</li><li>b c</li></ul>");
}

#[test]
fn localized_picks_the_current_language() {
    let renderer = Renderer::builder().template("t", "{{ title | localized }}").unwrap().locale("bg").build();
    assert_eq!(renderer.render("t", json!({ "title": { "en": "Hello", "bg": "Здравей" } })).unwrap(), "Здравей");
}

#[test]
fn fill_replaces_named_placeholders_and_escapes() {
    let renderer = Renderer::builder().template("t", "{{ msg | fill(name=user) }}").unwrap().build();
    let html = renderer.render("t", json!({ "msg": "Hi {{name}}!", "user": "<Ann>" })).unwrap();
    assert_eq!(html, "Hi &lt;Ann&gt;!");
}

#[test]
fn uri_component_matches_encode_uri_component() {
    let renderer = Renderer::builder().template("t", "{{ v | uri_component }}").unwrap().build();
    assert_eq!(renderer.render("t", json!({ "v": "/a b?x=1&y=ж" })).unwrap(), "%2Fa%20b%3Fx%3D1%26y%3D%D0%B6");
}
