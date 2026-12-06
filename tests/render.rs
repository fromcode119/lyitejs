use lyitejs::Renderer;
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
    assert_eq!(
        renderer.render("main.html", &data).unwrap(),
        fixture("card", "expected.html")
    );
}

#[test]
fn escapes_text_and_attributes_like_react() {
    let renderer = Renderer::builder()
        .template("t", r#"<a title="{{ v }}">{{ v }}</a>"#)
        .unwrap()
        .build();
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
    let renderer = Renderer::builder()
        .template("t", "[{{ none_here }}|{{ v }}]")
        .unwrap()
        .build();
    assert_eq!(renderer.render("t", json!({ "v": null })).unwrap(), "[|]");
}

#[test]
fn numbers_print_like_javascript() {
    let renderer = Renderer::builder()
        .template("t", "{{ a }} {{ b }} {{ c }} {{ d }} {{ e }}")
        .unwrap()
        .build();
    let html = renderer
        .render("t", json!({ "a": 3.0, "b": 0.1, "c": 1e21, "d": 1.5e-7, "e": -42 }))
        .unwrap();
    assert_eq!(html, "3 0.1 1e+21 1.5e-7 -42");
}

#[test]
fn indentation_and_line_breaks_are_not_markup() {
    let renderer = Renderer::builder()
        .template("t", "<ul>\n    <li>a</li>\n    <li>b c</li>\n</ul>\n")
        .unwrap()
        .build();
    assert_eq!(
        renderer.render("t", json!({})).unwrap(),
        "<ul><li>a</li><li>b c</li></ul>"
    );
}

#[test]
fn localized_picks_the_current_language() {
    let renderer = Renderer::builder()
        .template("t", "{{ title | localized }}")
        .unwrap()
        .build();
    let title = json!({ "en": "Hello", "bg": "Здравей" });
    assert_eq!(
        renderer.render("t", json!({ "locale": "bg", "title": title })).unwrap(),
        "Здравей"
    );
    assert_eq!(
        renderer.render("t", json!({ "locale": "en", "title": title })).unwrap(),
        "Hello"
    );
}

#[test]
fn fill_replaces_named_placeholders_and_escapes() {
    let renderer = Renderer::builder()
        .template("t", "{{ msg | fill(name=user) }}")
        .unwrap()
        .build();
    let html = renderer
        .render("t", json!({ "msg": "Hi {{name}}!", "user": "<Ann>" }))
        .unwrap();
    assert_eq!(html, "Hi &lt;Ann&gt;!");
}

#[test]
fn uri_component_matches_encode_uri_component() {
    let renderer = Renderer::builder()
        .template("t", "{{ v | uri_component }}")
        .unwrap()
        .build();
    assert_eq!(
        renderer.render("t", json!({ "v": "/a b?x=1&y=ж" })).unwrap(),
        "%2Fa%20b%3Fx%3D1%26y%3D%D0%B6"
    );
}

fn react_rules() -> (serde_json::Value, serde_json::Value) {
    let cases = serde_json::from_str(&fixture("react-rules", "cases.json")).unwrap();
    let expected = serde_json::from_str(&fixture("react-rules", "expected.json")).unwrap();
    (cases, expected)
}

#[test]
fn attributes_match_react_for_every_case() {
    let (cases, expected) = react_rules();
    let renderer = Renderer::builder()
        .template("t", "<i{{ attrs(p) }}></i>")
        .unwrap()
        .build();
    for (index, props) in cases["attrs"].as_array().unwrap().iter().enumerate() {
        let html = renderer.render("t", json!({ "p": props })).unwrap();
        assert_eq!(
            html,
            expected["attrs"][index].as_str().unwrap(),
            "case {index}: {props}"
        );
    }
}

#[test]
fn text_children_match_react_for_every_case() {
    let (cases, expected) = react_rules();
    let renderer = Renderer::builder()
        .template("t", "<p>{{ text(*c) }}</p>")
        .unwrap()
        .build();
    for (index, children) in cases["text"].as_array().unwrap().iter().enumerate() {
        let html = renderer.render("t", json!({ "c": children })).unwrap();
        assert_eq!(
            html,
            expected["text"][index].as_str().unwrap(),
            "case {index}: {children}"
        );
    }
}

#[test]
fn json_script_cannot_close_the_script_tag() {
    let renderer = Renderer::builder()
        .template("t", "{{ d | json_script }}")
        .unwrap()
        .build();
    let html = renderer
        .render("t", json!({ "d": { "x": "</script><!-- & \u{2028}" } }))
        .unwrap();
    assert_eq!(html, r#"{"x":"\u003c/script\u003e\u003c!-- \u0026 \u2028"}"#);
    let back: serde_json::Value = serde_json::from_str(&html).unwrap();
    assert_eq!(back["x"], "</script><!-- & \u{2028}");
}

#[test]
fn a_runaway_template_stops_instead_of_hanging() {
    let renderer = Renderer::builder()
        .template(
            "t",
            "{% for a in range(10000) %}{% for b in range(10000) %}x{% endfor %}{% endfor %}",
        )
        .unwrap()
        .fuel(Some(100_000))
        .build();
    assert!(renderer.render("t", json!({})).is_err());
}

#[test]
fn form_controls_match_react_for_every_case() {
    let cases: serde_json::Value = serde_json::from_str(&fixture("react-rules", "form-cases.json")).unwrap();
    let expected: serde_json::Value = serde_json::from_str(&fixture("react-rules", "form-expected.json")).unwrap();
    let renderer = Renderer::builder()
        .template("element", "{% if tag == 'input' %}<input{{ attrs(p, tag=tag) }}/>{% else %}<{{ tag }}{{ attrs(p, tag=tag) }}></{{ tag }}>{% endif %}")
        .unwrap()
        .template("option", "<select{{ attrs(s, tag='select') }}><option{{ attrs(o, tag='option', select=select_value(s), label=label) }}>{{ text(label) }}</option></select>")
        .unwrap()
        .template("textarea", "<textarea{{ attrs(p, tag='textarea') }}>{{ textarea_content(p) }}</textarea>")
        .unwrap()
        .build();
    for (index, case) in cases["elements"].as_array().unwrap().iter().enumerate() {
        let html = renderer
            .render("element", json!({ "tag": case[0], "p": case[1] }))
            .unwrap();
        assert_eq!(
            html,
            expected["elements"][index].as_str().unwrap(),
            "element {index}: {case}"
        );
    }
    for (index, case) in cases["options"].as_array().unwrap().iter().enumerate() {
        let html = renderer
            .render("option", json!({ "s": case[0], "o": case[1], "label": case[2] }))
            .unwrap();
        assert_eq!(
            html,
            expected["options"][index].as_str().unwrap(),
            "option {index}: {case}"
        );
    }
    for (index, props) in cases["textareas"].as_array().unwrap().iter().enumerate() {
        let html = renderer.render("textarea", json!({ "p": props })).unwrap();
        assert_eq!(
            html,
            expected["textareas"][index].as_str().unwrap(),
            "textarea {index}: {props}"
        );
    }
}

#[test]
fn javascript_urls_are_blocked_on_every_url_attribute() {
    let renderer = Renderer::builder()
        .template("t", "<i{{ attrs(p) }}></i>")
        .unwrap()
        .build();
    let blocked =
        "javascript:throw new Error(&#x27;React has blocked a javascript: URL as a security precaution.&#x27;)";
    for name in [
        "HREF",
        "Src",
        "poster",
        "data",
        "cite",
        "background",
        "ping",
        "formaction",
        "xlink:href",
        "codebase",
    ] {
        let html = renderer
            .render("t", json!({ "p": { name: " JaVa\tscript:alert(1)" } }))
            .unwrap();
        assert_eq!(html, format!("<i {name}=\"{blocked}\"></i>"), "{name}");
    }
    let safe = renderer
        .render(
            "t",
            json!({ "p": { "poster": "/a.jpg", "title": "javascript:is-just-text" } }),
        )
        .unwrap();
    assert_eq!(safe, r#"<i poster="/a.jpg" title="javascript:is-just-text"></i>"#);
}

#[test]
fn directories_mount_under_a_prefix_and_include_each_other() {
    let base = std::env::temp_dir().join(format!("lyitejs-mount-{}", std::process::id()));
    let (theme, plugin) = (base.join("theme"), base.join("plugin"));
    std::fs::create_dir_all(theme.join("blocks")).unwrap();
    std::fs::create_dir_all(&plugin).unwrap();
    std::fs::write(
        theme.join("page.html"),
        "<main>{% include 'plugins/shop/card.html' %}</main>",
    )
    .unwrap();
    std::fs::write(plugin.join("card.html"), "<b>{{ name }}</b>").unwrap();
    let renderer = Renderer::builder()
        .templates_dir(&theme)
        .unwrap()
        .templates_dir_as("plugins/shop", &plugin)
        .unwrap()
        .build();
    assert_eq!(
        renderer.render("page.html", json!({ "name": "x" })).unwrap(),
        "<main><b>x</b></main>"
    );
    assert!(Renderer::builder().templates_dir_as("../up", &plugin).is_err());
    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn a_report_names_the_templates_used_and_the_paths_read() {
    let renderer = Renderer::builder()
        .template(
            "page.html",
            "<h1>{{ t.nav.home }}</h1>{% include 'plugins/shop/card.html' %}{% for k in t.footer %}{{ k }}{% endfor %}",
        )
        .unwrap()
        .template("plugins/shop/card.html", "<b>{{ t.shop.buy }} {{ price }}</b>")
        .unwrap()
        .template("plugins/other/unused.html", "x")
        .unwrap()
        .build();
    let data = json!({
        "price": 5,
        "t": { "nav": { "home": "Начало", "about": "За нас" }, "shop": { "buy": "Купи" }, "footer": { "a": 1, "b": 2 } }
    });
    let report = renderer
        .render_report("page.html", data.clone(), &["t".to_string()])
        .unwrap();
    assert_eq!(report.html, "<h1>Начало</h1><b>Купи 5</b>ab");
    assert_eq!(report.html, renderer.render("page.html", &data).unwrap());
    assert_eq!(report.templates, vec!["page.html", "plugins/shop/card.html"]);
    assert_eq!(report.reads["t"], vec!["footer", "nav.home", "shop.buy"]);
}

#[test]
fn javascript_split_replace_and_once() {
    let renderer = lyitejs::Renderer::builder()
        .template(
            "t.html",
            r#"{{ a|js_split("\*\*(.+?)\*\*")|join("/") }}|{{ "x,y,,z"|js_split(",")|join("/") }}|{{ "abc"|js_split("")|join("/") }}|{{ "a1b2c"|js_split("(\d)")|join("/") }}|{{ h|lower|js_replace("[^\p{L}\p{N}]+", "-")|js_replace("^-+|-+$", "") }}|{{ "ab12"|js_replace("(\d)", "[$1x]") }}|{{ "ab"|js_replace("b", "$&$&$$") }}|{% for i in [1, 2, 3] %}{% if once("k") %}first{% endif %}{% endfor %}"#,
        )
        .unwrap()
        .build();
    let data = serde_json::json!({ "a": "a **b** c **d**", "h": "  Политика за поверителност! 2026 " });
    let expected = r#"a /b/ c /d/|x/y//z|a/b/c|a/1/b/2/c|политика-за-поверителност-2026|ab[1x][2x]|abb$|first"#;
    assert_eq!(renderer.render("t.html", &data).unwrap(), expected);
    // `once` starts over on every render.
    assert_eq!(renderer.render("t.html", &data).unwrap(), expected);
}

#[test]
fn raw_blocks_keep_their_line_breaks() {
    let renderer = lyitejs::Renderer::builder()
        .template(
            "r.html",
            "<div>\n  {% raw %}<style>a {\n  b: c;\n}</style>{% endraw %}\n  <p>{{ x }}</p>\n</div>",
        )
        .unwrap()
        .build();
    let html = renderer.render("r.html", serde_json::json!({ "x": 1 })).unwrap();
    assert_eq!(html, "<div><style>a {\n  b: c;\n}</style><p>1</p></div>");
}
