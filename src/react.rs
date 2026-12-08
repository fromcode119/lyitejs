//! What React's server renderer writes for props, styles and text, ported rule for rule from
//! `react-dom/server` (React 19). Templates call these so the markup is the bytes React would write.

use crate::{escape, js_number};
use minijinja::value::{Value, ValueKind};

/// CSS properties React prints without `px` when given a number.
const UNITLESS: &[&str] = &[
    "animationIterationCount",
    "aspectRatio",
    "borderImageOutset",
    "borderImageSlice",
    "borderImageWidth",
    "boxFlex",
    "boxFlexGroup",
    "boxOrdinalGroup",
    "columnCount",
    "columns",
    "flex",
    "flexGrow",
    "flexPositive",
    "flexShrink",
    "flexNegative",
    "flexOrder",
    "gridArea",
    "gridRow",
    "gridRowEnd",
    "gridRowSpan",
    "gridRowStart",
    "gridColumn",
    "gridColumnEnd",
    "gridColumnSpan",
    "gridColumnStart",
    "fontWeight",
    "lineClamp",
    "lineHeight",
    "opacity",
    "order",
    "orphans",
    "scale",
    "tabSize",
    "widows",
    "zIndex",
    "zoom",
    "fillOpacity",
    "floodOpacity",
    "stopOpacity",
    "strokeDasharray",
    "strokeDashoffset",
    "strokeMiterlimit",
    "strokeOpacity",
    "strokeWidth",
    "MozAnimationIterationCount",
    "MozBoxFlex",
    "MozBoxFlexGroup",
    "MozLineClamp",
    "msAnimationIterationCount",
    "msFlex",
    "msZoom",
    "msFlexGrow",
    "msFlexNegative",
    "msFlexOrder",
    "msFlexPositive",
    "msFlexShrink",
    "msGridColumn",
    "msGridColumnSpan",
    "msGridRow",
    "msGridRowSpan",
    "WebkitAnimationIterationCount",
    "WebkitBoxFlex",
    "WebKitBoxFlexGroup",
    "WebkitBoxOrdinalGroup",
    "WebkitColumnCount",
    "WebkitColumns",
    "WebkitFlex",
    "WebkitFlexGrow",
    "WebkitFlexPositive",
    "WebkitFlexShrink",
    "WebkitLineClamp",
];

/// Prop names React writes under another attribute name.
const ALIASES: &[(&str, &str)] = &[
    ("acceptCharset", "accept-charset"),
    ("htmlFor", "for"),
    ("httpEquiv", "http-equiv"),
    ("crossOrigin", "crossorigin"),
    ("accentHeight", "accent-height"),
    ("alignmentBaseline", "alignment-baseline"),
    ("arabicForm", "arabic-form"),
    ("baselineShift", "baseline-shift"),
    ("capHeight", "cap-height"),
    ("clipPath", "clip-path"),
    ("clipRule", "clip-rule"),
    ("colorInterpolation", "color-interpolation"),
    ("colorInterpolationFilters", "color-interpolation-filters"),
    ("colorProfile", "color-profile"),
    ("colorRendering", "color-rendering"),
    ("dominantBaseline", "dominant-baseline"),
    ("enableBackground", "enable-background"),
    ("fillOpacity", "fill-opacity"),
    ("fillRule", "fill-rule"),
    ("floodColor", "flood-color"),
    ("floodOpacity", "flood-opacity"),
    ("fontFamily", "font-family"),
    ("fontSize", "font-size"),
    ("fontSizeAdjust", "font-size-adjust"),
    ("fontStretch", "font-stretch"),
    ("fontStyle", "font-style"),
    ("fontVariant", "font-variant"),
    ("fontWeight", "font-weight"),
    ("glyphName", "glyph-name"),
    ("glyphOrientationHorizontal", "glyph-orientation-horizontal"),
    ("glyphOrientationVertical", "glyph-orientation-vertical"),
    ("horizAdvX", "horiz-adv-x"),
    ("horizOriginX", "horiz-origin-x"),
    ("imageRendering", "image-rendering"),
    ("letterSpacing", "letter-spacing"),
    ("lightingColor", "lighting-color"),
    ("markerEnd", "marker-end"),
    ("markerMid", "marker-mid"),
    ("markerStart", "marker-start"),
    ("overlinePosition", "overline-position"),
    ("overlineThickness", "overline-thickness"),
    ("paintOrder", "paint-order"),
    ("panose-1", "panose-1"),
    ("pointerEvents", "pointer-events"),
    ("renderingIntent", "rendering-intent"),
    ("shapeRendering", "shape-rendering"),
    ("stopColor", "stop-color"),
    ("stopOpacity", "stop-opacity"),
    ("strikethroughPosition", "strikethrough-position"),
    ("strikethroughThickness", "strikethrough-thickness"),
    ("strokeDasharray", "stroke-dasharray"),
    ("strokeDashoffset", "stroke-dashoffset"),
    ("strokeLinecap", "stroke-linecap"),
    ("strokeLinejoin", "stroke-linejoin"),
    ("strokeMiterlimit", "stroke-miterlimit"),
    ("strokeOpacity", "stroke-opacity"),
    ("strokeWidth", "stroke-width"),
    ("textAnchor", "text-anchor"),
    ("textDecoration", "text-decoration"),
    ("textRendering", "text-rendering"),
    ("transformOrigin", "transform-origin"),
    ("underlinePosition", "underline-position"),
    ("underlineThickness", "underline-thickness"),
    ("unicodeBidi", "unicode-bidi"),
    ("unicodeRange", "unicode-range"),
    ("unitsPerEm", "units-per-em"),
    ("vAlphabetic", "v-alphabetic"),
    ("vHanging", "v-hanging"),
    ("vIdeographic", "v-ideographic"),
    ("vMathematical", "v-mathematical"),
    ("vectorEffect", "vector-effect"),
    ("vertAdvY", "vert-adv-y"),
    ("vertOriginX", "vert-origin-x"),
    ("vertOriginY", "vert-origin-y"),
    ("wordSpacing", "word-spacing"),
    ("writingMode", "writing-mode"),
    ("xmlnsXlink", "xmlns:xlink"),
    ("xHeight", "x-height"),
];

const BOOLEAN: &[&str] = &[
    "inert",
    "allowFullScreen",
    "async",
    "autoPlay",
    "controls",
    "default",
    "defer",
    "disabled",
    "disablePictureInPicture",
    "disableRemotePlayback",
    "formNoValidate",
    "hidden",
    "loop",
    "noModule",
    "noValidate",
    "open",
    "playsInline",
    "readOnly",
    "required",
    "reversed",
    "scoped",
    "seamless",
    "itemScope",
];

const STRINGIFIED: &[&str] = &[
    "contentEditable",
    "spellCheck",
    "draggable",
    "value",
    "autoReverse",
    "externalResourcesRequired",
    "focusable",
    "preserveAlpha",
];

/// Attributes whose value a browser may load or follow as a URL, compared in lower case.
const URL_ATTRIBUTES: &[&str] = &[
    "href",
    "src",
    "action",
    "formaction",
    "xlink:href",
    "poster",
    "data",
    "codebase",
    "cite",
    "background",
    "ping",
    "srcset",
    "manifest",
    "longdesc",
    "archive",
    "profile",
    "usemap",
    "lowsrc",
    "dynsrc",
];

const BLOCKED_URL: &str = "javascript:throw new Error('React has blocked a javascript: URL as a security precaution.')";

fn is_nothing(value: &Value) -> bool {
    value.is_undefined() || value.is_none()
}

fn number_text(value: &Value) -> String {
    let text = value.to_string();
    if text.bytes().all(|b| b.is_ascii_digit() || b == b'-') {
        return text;
    }
    f64::try_from(value.clone()).map(js_number).unwrap_or(text)
}

/// JavaScript's `"" + value`.
pub fn js_string(value: &Value) -> String {
    match value.kind() {
        ValueKind::Undefined => "undefined".into(),
        ValueKind::None => "null".into(),
        ValueKind::Bool => {
            if value.is_true() {
                "true".into()
            } else {
                "false".into()
            }
        }
        ValueKind::Number => number_text(value),
        ValueKind::Seq | ValueKind::Iterable => value
            .try_iter()
            .map(|items| {
                items
                    .map(|item| {
                        if is_nothing(&item) {
                            String::new()
                        } else {
                            js_string(&item)
                        }
                    })
                    .collect::<Vec<_>>()
                    .join(",")
            })
            .unwrap_or_default(),
        ValueKind::Map => "[object Object]".into(),
        _ => value.as_str().map(str::to_string).unwrap_or_else(|| value.to_string()),
    }
}

/// JavaScript truthiness.
pub fn js_truthy(value: &Value) -> bool {
    match value.kind() {
        ValueKind::Undefined | ValueKind::None => false,
        ValueKind::Bool => value.is_true(),
        ValueKind::Number => f64::try_from(value.clone())
            .map(|n| n != 0.0 && !n.is_nan())
            .unwrap_or(false),
        ValueKind::String => value.as_str().map(|s| !s.is_empty()).unwrap_or(false),
        _ => true,
    }
}

/// JavaScript's `Number(value)`, enough for React's `isNaN` and `>= 1` checks.
fn js_to_number(value: &Value) -> f64 {
    match value.kind() {
        ValueKind::Undefined => f64::NAN,
        ValueKind::None => 0.0,
        ValueKind::Bool => {
            if value.is_true() {
                1.0
            } else {
                0.0
            }
        }
        ValueKind::Number => f64::try_from(value.clone()).unwrap_or(f64::NAN),
        ValueKind::String => {
            let text = value.as_str().unwrap_or("").trim();
            match text {
                "" => 0.0,
                "Infinity" | "+Infinity" => f64::INFINITY,
                "-Infinity" => f64::NEG_INFINITY,
                _ if text.starts_with("0x") || text.starts_with("0X") => i64::from_str_radix(&text[2..], 16)
                    .map(|n| n as f64)
                    .unwrap_or(f64::NAN),
                _ if text.chars().any(|c| c.is_ascii_alphabetic() && c != 'e' && c != 'E') => f64::NAN,
                _ => text.parse::<f64>().unwrap_or(f64::NAN),
            }
        }
        ValueKind::Seq => {
            let items: Vec<Value> = value.try_iter().map(|i| i.collect()).unwrap_or_default();
            match items.len() {
                0 => 0.0,
                1 => js_to_number(&items[0]),
                _ => f64::NAN,
            }
        }
        _ => f64::NAN,
    }
}

/// React's check for a `javascript:` URL, tolerant of the control characters browsers ignore.
fn is_javascript_url(url: &str) -> bool {
    let mut chars = url.chars().skip_while(|c| (*c as u32) <= 0x20).peekable();
    for expected in "javascript".chars() {
        match chars.next() {
            Some(c) if c.eq_ignore_ascii_case(&expected) => {}
            _ => return false,
        }
        while matches!(chars.peek(), Some('\r' | '\n' | '\t')) {
            chars.next();
        }
    }
    chars.next() == Some(':')
}

fn is_attribute_name_safe(name: &str) -> bool {
    let mut chars = name.chars();
    let start_ok = |c: char| {
        c.is_ascii_alphabetic() || c == ':' || c == '_' || (c as u32 >= 0xC0 && c != '\u{D7}' && c != '\u{F7}')
    };
    match chars.next() {
        Some(first) if start_ok(first) => {
            chars.all(|c| start_ok(c) || c.is_ascii_digit() || c == '-' || c == '.' || c == '\u{B7}')
        }
        _ => false,
    }
}

fn hyphenate(name: &str) -> String {
    let mut out = String::with_capacity(name.len() + 4);
    for ch in name.chars() {
        if ch.is_ascii_uppercase() {
            out.push('-');
        }
        out.extend(ch.to_lowercase());
    }
    if out.starts_with("ms-") {
        out.insert(0, '-');
    }
    out
}

/// The declarations React writes for a `style` object, already escaped; empty when nothing is written.
pub fn css(style: &Value) -> String {
    let mut parts: Vec<String> = Vec::new();
    let Ok(keys) = style.try_iter() else {
        return String::new();
    };
    for key in keys {
        let name = js_string(&key);
        let value = style.get_item(&key).unwrap_or(Value::UNDEFINED);
        if is_nothing(&value) || value.kind() == ValueKind::Bool || value.as_str() == Some("") {
            continue;
        }
        let declaration = if name.starts_with("--") {
            format!("{}:{}", escape(&name), escape(js_string(&value).trim()))
        } else {
            let text = if value.kind() == ValueKind::Number {
                let number = js_to_number(&value);
                if number == 0.0 || UNITLESS.contains(&name.as_str()) {
                    js_string(&value)
                } else {
                    format!("{}px", js_string(&value))
                }
            } else {
                escape(js_string(&value).trim())
            };
            format!("{}:{text}", escape(&hyphenate(&name)))
        };
        parts.push(declaration);
    }
    parts.join(";")
}

fn push(out: &mut String, name: &str, value: &str) {
    out.push(' ');
    out.push_str(name);
    out.push_str("=\"");
    out.push_str(value);
    out.push('"');
}

fn push_string(out: &mut String, name: &str, value: &Value) {
    if value.kind() != ValueKind::Bool {
        push(out, name, &escape(&js_string(value)));
    }
}

/// The attributes React writes for one prop, appended to `out`.
fn push_attribute(out: &mut String, name: &str, value: &Value) {
    match name {
        "className" => push_string(out, "class", value),
        "tabIndex" => push_string(out, "tabindex", value),
        "dir" | "role" | "viewBox" | "width" | "height" => push_string(out, name, value),
        "style" => {
            let declarations = css(value);
            if !declarations.is_empty() {
                push(out, "style", &declarations);
            }
        }
        "src" | "href" | "action" | "formAction" => {
            if (name == "src" || name == "href") && value.as_str() == Some("") {
                return;
            }
            if value.kind() == ValueKind::Bool {
                return;
            }
            let url = js_string(value);
            let url = if is_javascript_url(&url) {
                BLOCKED_URL.to_string()
            } else {
                url
            };
            push(out, name, &escape(&url));
        }
        "defaultValue"
        | "defaultChecked"
        | "innerHTML"
        | "suppressContentEditableWarning"
        | "suppressHydrationWarning"
        | "ref"
        | "key"
        | "children"
        | "dangerouslySetInnerHTML" => {}
        "autoFocus" | "multiple" | "muted" => {
            if js_truthy(value) {
                push(out, &name.to_lowercase(), "");
            }
        }
        "xlinkHref" => {
            if value.kind() != ValueKind::Bool {
                let url = js_string(value);
                let url = if is_javascript_url(&url) {
                    BLOCKED_URL.to_string()
                } else {
                    url
                };
                push(out, "xlink:href", &escape(&url));
            }
        }
        _ if STRINGIFIED.contains(&name) => push(out, name, &escape(&js_string(value))),
        _ if BOOLEAN.contains(&name) => {
            if js_truthy(value) {
                push(out, name, "");
            }
        }
        "capture" | "download" => {
            if value.kind() == ValueKind::Bool {
                if value.is_true() {
                    push(out, name, "");
                }
            } else {
                push(out, name, &escape(&js_string(value)));
            }
        }
        "cols" | "rows" | "size" | "span" => {
            let number = js_to_number(value);
            if !number.is_nan() && number >= 1.0 {
                push(out, name, &escape(&js_string(value)));
            }
        }
        "rowSpan" | "start" => {
            if !js_to_number(value).is_nan() {
                push(out, name, &escape(&js_string(value)));
            }
        }
        "xlinkActuate" => push_string(out, "xlink:actuate", value),
        "xlinkArcrole" => push_string(out, "xlink:arcrole", value),
        "xlinkRole" => push_string(out, "xlink:role", value),
        "xlinkShow" => push_string(out, "xlink:show", value),
        "xlinkTitle" => push_string(out, "xlink:title", value),
        "xlinkType" => push_string(out, "xlink:type", value),
        "xmlBase" => push_string(out, "xml:base", value),
        "xmlLang" => push_string(out, "xml:lang", value),
        "xmlSpace" => push_string(out, "xml:space", value),
        _ => {
            let bytes = name.as_bytes();
            if bytes.len() > 2 && (bytes[0] | 0x20) == b'o' && (bytes[1] | 0x20) == b'n' {
                return;
            }
            let name = ALIASES
                .iter()
                .find(|(prop, _)| *prop == name)
                .map(|(_, attr)| *attr)
                .unwrap_or(name);
            if !is_attribute_name_safe(name) {
                return;
            }
            if value.kind() == ValueKind::Bool {
                let prefix = name.to_lowercase();
                if !prefix.starts_with("data-") && !prefix.starts_with("aria-") {
                    return;
                }
            }
            let text = js_string(value);
            // React checks only the URL props above, by their exact names. Any other spelling or URL-bearing
            // attribute is checked here too, so data can never place a `javascript:` URL in the page.
            let lower = name.to_ascii_lowercase();
            let text = if URL_ATTRIBUTES.contains(&lower.as_str()) && is_javascript_url(&text) {
                BLOCKED_URL.to_string()
            } else {
                text
            };
            push(out, name, &escape(&text));
        }
    }
}

/// All attributes React writes for a props object, in prop order, each starting with a space.
pub fn attrs(props: &Value) -> String {
    let mut out = String::new();
    let Ok(keys) = props.try_iter() else { return out };
    for key in keys {
        let value = props.get_item(&key).unwrap_or(Value::UNDEFINED);
        if !is_nothing(&value) {
            push_attribute(&mut out, &js_string(&key), &value);
        }
    }
    out
}

fn collect_text(value: &Value, pieces: &mut Vec<String>) {
    match value.kind() {
        ValueKind::Undefined | ValueKind::None | ValueKind::Bool => {}
        ValueKind::Seq | ValueKind::Iterable => {
            if let Ok(items) = value.try_iter() {
                for item in items {
                    collect_text(&item, pieces);
                }
            }
        }
        _ => {
            let text = js_string(value);
            if !text.is_empty() {
                pieces.push(escape(&text));
            }
        }
    }
}

/// Children that are text, written the way React writes them: escaped, with `<!-- -->` between neighbours.
pub fn text(children: &[Value]) -> String {
    let mut pieces = Vec::new();
    for child in children {
        collect_text(child, &mut pieces);
    }
    pieces.join("<!-- -->")
}

/// JSON safe to place inside `<script type="application/json">`: no `</script>`, no `<!--`, no line separators.
pub fn json_script(value: &Value) -> String {
    let json = serde_json::to_string(value).unwrap_or_else(|_| "null".into());
    let mut out = String::with_capacity(json.len());
    for ch in json.chars() {
        match ch {
            '<' => out.push_str("\\u003c"),
            '>' => out.push_str("\\u003e"),
            '&' => out.push_str("\\u0026"),
            '\u{2028}' => out.push_str("\\u2028"),
            '\u{2029}' => out.push_str("\\u2029"),
            _ => out.push(ch),
        }
    }
    out
}

fn prop(props: &Value, name: &str) -> Option<Value> {
    props.get_attr(name).ok().filter(|value| !is_nothing(value))
}

/// Props React takes out of the normal order for an element and writes after the others.
fn deferred_props(tag: &str) -> &'static [&'static str] {
    match tag {
        "input" => &[
            "name",
            "formAction",
            "formEncType",
            "formMethod",
            "formTarget",
            "checked",
            "defaultChecked",
            "value",
            "defaultValue",
        ],
        "button" => &["name", "formAction", "formEncType", "formMethod", "formTarget"],
        "form" => &["action", "encType", "method", "target"],
        "select" | "textarea" => &["value", "defaultValue"],
        "option" => &["selected"],
        _ => &[],
    }
}

/// The value a `<select>` gives its options: `value`, or else `defaultValue`.
pub fn select_value(select_props: &Value) -> Value {
    prop(select_props, "value")
        .or_else(|| prop(select_props, "defaultValue"))
        .unwrap_or(Value::UNDEFINED)
}

/// Attributes of one element, with React's element rules for `input`, `button`, `form`, `select`,
/// `option` and `textarea`. For an `option`, `selected` is the enclosing select's value (see
/// [`select_value`]) and `label` is the option's text, used when the option has no `value`.
pub fn element_attrs(props: &Value, tag: &str, selected: Option<&Value>, label: Option<&str>) -> String {
    if is_custom_element(tag) {
        return custom_element_attrs(props);
    }
    let deferred = deferred_props(tag);
    let mut out = String::new();
    let Ok(keys) = props.try_iter() else { return out };
    for key in keys {
        let name = js_string(&key);
        let value = props.get_item(&key).unwrap_or(Value::UNDEFINED);
        if is_nothing(&value) || deferred.contains(&name.as_str()) {
            continue;
        }
        match (tag, name.as_str()) {
            // An empty link is still a link to the page itself.
            ("a", "href") if value.as_str() == Some("") => push(&mut out, "href", ""),
            // An `<object>` with no data loads nothing.
            ("object", "data") => {
                let url = js_string(&value);
                if !url.is_empty() {
                    let url = if is_javascript_url(&url) {
                        BLOCKED_URL.to_string()
                    } else {
                        url
                    };
                    push(&mut out, "data", &escape(&url));
                }
            }
            _ => push_attribute(&mut out, &name, &value),
        }
    }
    match tag {
        "input" | "button" | "form" => {
            for name in deferred.iter().take(if tag == "form" { 4 } else { 5 }) {
                if let Some(value) = prop(props, name) {
                    push_attribute(&mut out, name, &value);
                }
            }
            if tag == "input" {
                if let Some(checked) = prop(props, "checked").or_else(|| prop(props, "defaultChecked")) {
                    if js_truthy(&checked) {
                        push(&mut out, "checked", "");
                    }
                }
                if let Some(value) = prop(props, "value").or_else(|| prop(props, "defaultValue")) {
                    push_attribute(&mut out, "value", &value);
                }
            }
        }
        "option" => {
            let chosen = match selected.filter(|value| !is_nothing(value)) {
                Some(selected) => {
                    let own = prop(props, "value")
                        .map(|v| js_string(&v))
                        .unwrap_or_else(|| label.unwrap_or("").to_string());
                    if matches!(selected.kind(), ValueKind::Seq) {
                        selected
                            .try_iter()
                            .map(|mut items| items.any(|item| js_string(&item) == own))
                            .unwrap_or(false)
                    } else {
                        js_string(selected) == own
                    }
                }
                None => prop(props, "selected").is_some_and(|value| js_truthy(&value)),
            };
            if chosen {
                push(&mut out, "selected", "");
            }
        }
        _ => {}
    }
    out
}

/// The text of a `<script>` or `<style>` as React writes it: unescaped, except that `<s` + `rest` (`cript`, `tyle`)
/// in any case, after `<` or `</`, has its `s` written as `lower` (or `upper` for `S`), so the text cannot close
/// the element.
pub fn raw_text(text: &str, rest: &str, lower: &str, upper: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = String::with_capacity(text.len());
    let mut last = 0;
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'<' {
            let at = if bytes.get(i + 1) == Some(&b'/') { i + 2 } else { i + 1 };
            let s = bytes.get(at).copied();
            let tail = bytes.get(at + 1..at + 1 + rest.len());
            if matches!(s, Some(b's' | b'S')) && tail.is_some_and(|t| t.eq_ignore_ascii_case(rest.as_bytes())) {
                out.push_str(&text[last..at]);
                out.push_str(if s == Some(b's') { lower } else { upper });
                last = at + 1;
                i = at + 1;
                continue;
            }
        }
        i += 1;
    }
    out.push_str(&text[last..]);
    out
}

/// Whether React writes `tag` as a custom element: a name with a `-`, except the SVG and MathML elements whose
/// names have one.
pub fn is_custom_element(tag: &str) -> bool {
    tag.contains('-')
        && !matches!(
            tag,
            "annotation-xml"
                | "color-profile"
                | "font-face"
                | "font-face-src"
                | "font-face-uri"
                | "font-face-format"
                | "font-face-name"
                | "missing-glyph"
        )
}

/// The attributes of a custom element (see [`is_custom_element`]): every prop under its own name, `true` as an empty
/// value, and nothing for `false` or an object; only `className` and `style` are translated.
fn custom_element_attrs(props: &Value) -> String {
    let mut out = String::new();
    let Ok(keys) = props.try_iter() else { return out };
    for key in keys {
        let name = js_string(&key);
        let value = props.get_item(&key).unwrap_or(Value::UNDEFINED);
        if is_nothing(&value) {
            continue;
        }
        match name.as_str() {
            "style" => {
                let declarations = css(&value);
                if !declarations.is_empty() {
                    push(&mut out, "style", &declarations);
                }
            }
            "children"
            | "dangerouslySetInnerHTML"
            | "suppressContentEditableWarning"
            | "suppressHydrationWarning"
            | "ref"
            | "key" => {}
            _ if !is_attribute_name_safe(&name) => {}
            _ => {
                let attr = if name == "className" { "class" } else { name.as_str() };
                match value.kind() {
                    ValueKind::Bool if value.is_true() => push(&mut out, attr, ""),
                    ValueKind::Bool | ValueKind::Seq | ValueKind::Map | ValueKind::Iterable => {}
                    _ => {
                        // As for any element, data never places a `javascript:` URL in the page.
                        let text = js_string(&value);
                        let lower = attr.to_ascii_lowercase();
                        let text = if URL_ATTRIBUTES.contains(&lower.as_str()) && is_javascript_url(&text) {
                            BLOCKED_URL.to_string()
                        } else {
                            text
                        };
                        push(&mut out, attr, &escape(&text));
                    }
                }
            }
        }
    }
    out
}

/// The content React writes inside `<textarea>`: its `value`, or `defaultValue`, escaped. A value that
/// starts with a line break gets one more, because the browser drops the first.
pub fn textarea_content(props: &Value) -> String {
    let Some(value) = prop(props, "value")
        .or_else(|| prop(props, "defaultValue"))
        .or_else(|| prop(props, "children"))
    else {
        return String::new();
    };
    let text = js_string(&value);
    let lead = if value.kind() == ValueKind::String && text.starts_with('\n') {
        "\n"
    } else {
        ""
    };
    format!("{lead}{}", escape(&text))
}
