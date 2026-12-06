//! Compiled pages: a page's React components, run once at publish time by the Lyite compiler, written down
//! as a program. A request only fills the program with the page's data; no component runs on the server.
//!
//! A page folder holds:
//! - `program.json`: the page as a tree. Fixed parts are plain nodes; `{"$": [...]}` is text built from
//!   literal pieces and data paths; `{"$o": {...}}` is an attribute object with such texts inside;
//!   `{"r": n}` is computed part `n`.
//! - `computed.json`: for each computed part, the data paths it reads and its output for each set of values
//!   of those paths that has been computed.
//! - `data.json`: the data the page was published with.
//! - `meta.json` (optional): anything the caller of the compiler wrote beside the page. Lyite does not read
//!   it; it is handed, as `Page::meta`, to whatever finishes the page's answer.
//!
//! The node format is the one the compiler writes: `{"t": tag, "p": props, "c": children}` with `"v"` for
//! a void element, `"h"` for raw inner HTML and `"l"` for an option's label, `{"s": true, "c": [...]}` for a
//! resolved Suspense boundary and `{"s": true, "x": true, "c": fallback}` for one left to the client.

use crate::react::{element_attrs, select_value, textarea_content};
use minijinja::Value as Mv;
use serde_json::Value;
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::Path;

/// Results kept for each computed part; storing one more forgets the one stored first.
pub const DEFAULT_MAX_RESULTS: usize = 64;

enum Part {
    Lit(String),
    Path(Vec<Value>),
}

enum Ir {
    /// A fixed element, already written, with the image preloads it contributes.
    Raw { html: String, pre: Vec<(String, String)> },
    /// A fixed text node, already escaped.
    Text(String),
    /// A text node built from the data.
    Slot(Vec<Part>),
    /// An element whose own tag and attributes are fixed, with data only below it.
    Wrap { open: String, close: String, kids: Vec<Ir> },
    /// An element with data in its attributes.
    Elem {
        tag: String,
        props: Value,
        kids: Vec<Ir>,
        void: bool,
        h: Option<Value>,
        l: Option<Value>,
        scoped: bool,
    },
    /// A Suspense boundary: resolved, or (`x`) left to the client with its fallback.
    Susp { x: bool, kids: Vec<Ir> },
    /// A computed part: its output for the values of the data it reads.
    Comp(usize),
    /// A fixed write-once `<style>` (emotion's): written only where its key is first seen in the page.
    Style { id: u64, html: String },
}

/// A computed part's output, built like the page itself so its write-once styles are settled in the page.
struct Output {
    ir: Vec<Ir>,
}

struct Computed {
    deps: Vec<Vec<Value>>,
    results: HashMap<String, Output>,
    /// Outputs stored after loading, oldest first; only these are forgotten to make room.
    order: VecDeque<String>,
    /// Outputs the page was published with: never replaced or forgotten.
    published: HashSet<String>,
}

/// A computed part has no output yet for the values the data gives it.
#[derive(Debug, Clone)]
pub struct Missing {
    /// Which computed part.
    pub part: usize,
    /// The values of the data paths it reads, as JSON: the key its output is stored under.
    pub key: String,
}

/// A loaded page: its program, its computed parts and the data it was published with.
pub struct Page {
    root: Vec<Ir>,
    computed: Vec<Computed>,
    max_results: usize,
    /// The data the page was published with.
    pub data: Value,
    /// `meta.json` as written beside the page, or `null`.
    pub meta: Value,
}

// ---- React's writing rules ------------------------------------------------------------------------------
fn is_text(v: &Value) -> bool {
    v.is_string() || v.is_number()
}
fn write_text(v: &Value, out: &mut String) {
    match v {
        Value::String(s) => out.push_str(&crate::escape(s)),
        Value::Number(n) => out.push_str(&crate::js_number(n.as_f64().unwrap_or(0.0))),
        _ => {}
    }
}
fn write_kids(list: &Value, sel: Option<&Mv>, out: &mut String) {
    let Some(items) = list.as_array() else { return };
    let mut prev_text = false;
    for c in items {
        if is_text(c) {
            if prev_text {
                out.push_str("<!-- -->");
            }
            write_text(c, out);
            prev_text = true;
        } else {
            write_node(c, sel, out);
            prev_text = false;
        }
    }
}
fn write_node(n: &Value, sel: Option<&Mv>, out: &mut String) {
    if n.get("s").is_some() {
        let client = n.get("x").is_some();
        out.push_str(if client {
            "<!--$!--><template></template>"
        } else {
            "<!--$-->"
        });
        write_kids(&n["c"], sel, out);
        out.push_str("<!--/$-->");
        return;
    }
    let tag = n["t"].as_str().unwrap_or("");
    let props = Mv::from_serialize(&n["p"]);
    let h = n.get("h").and_then(|h| h.as_str());
    let l = n.get("l").and_then(|l| l.as_str());
    open_close(tag, &props, n.get("v").is_some(), h, l, sel, out, |sel, out| {
        write_kids(&n["c"], sel, out)
    });
}
#[allow(clippy::too_many_arguments)]
fn open_close(
    tag: &str,
    props: &Mv,
    void: bool,
    h: Option<&str>,
    label: Option<&str>,
    sel: Option<&Mv>,
    out: &mut String,
    body: impl FnOnce(Option<&Mv>, &mut String),
) {
    out.push('<');
    out.push_str(tag);
    match tag {
        "option" => {
            out.push_str(&element_attrs(props, tag, sel, label));
            out.push('>');
            body(None, out);
            out.push_str("</option>");
        }
        "textarea" => {
            out.push_str(&element_attrs(props, tag, None, None));
            out.push('>');
            out.push_str(&textarea_content(props));
            out.push_str("</textarea>");
        }
        "select" => {
            let s = select_value(props);
            out.push_str(&element_attrs(props, tag, None, None));
            out.push('>');
            body(Some(&s), out);
            out.push_str("</select>");
        }
        _ => {
            out.push_str(&element_attrs(props, tag, None, None));
            if void {
                out.push_str("/>");
                return;
            }
            out.push('>');
            match h {
                Some(h) => out.push_str(h),
                None => body(sel, out),
            }
            out.push_str("</");
            out.push_str(tag);
            out.push('>');
        }
    }
}

/// React 19 preloads an eagerly loaded image (outside `<noscript>` and `<picture>`) once per source, ahead of
/// the content.
fn img_preload(p: &Value) -> Option<(String, String)> {
    let src = p.get("src").and_then(|v| v.as_str());
    let set = p.get("srcSet").and_then(|v| v.as_str());
    let data = |s: Option<&str>| s.is_some_and(|s| s.len() >= 5 && s[..5].eq_ignore_ascii_case("data:"));
    if p.get("loading").and_then(|v| v.as_str()) == Some("lazy")
        || p.get("fetchPriority").and_then(|v| v.as_str()) == Some("low")
    {
        return None;
    }
    if !(src.is_some_and(|s| !s.is_empty()) || set.is_some_and(|s| !s.is_empty())) || data(src) || data(set) {
        return None;
    }
    let sizes = p.get("sizes").and_then(|v| v.as_str());
    let key = match set {
        Some(s) if !s.is_empty() => format!("{s}\n{}", sizes.unwrap_or("")),
        _ => src.unwrap_or("").to_string(),
    };
    let mut link = serde_json::Map::new();
    link.insert("rel".into(), "preload".into());
    link.insert("as".into(), "image".into());
    if set.is_none() {
        if let Some(s) = src {
            link.insert("href".into(), s.into());
        }
    }
    for (from, to) in [
        ("srcSet", "imageSrcSet"),
        ("sizes", "imageSizes"),
        ("integrity", "integrity"),
        ("type", "type"),
        ("fetchPriority", "fetchPriority"),
        ("referrerPolicy", "referrerPolicy"),
    ] {
        if let Some(v) = p.get(from) {
            if to != "imageSizes" || v.is_string() {
                link.insert(to.into(), v.clone());
            }
        }
    }
    if let Some(co) = p.get("crossOrigin").and_then(|v| v.as_str()) {
        link.insert(
            "crossOrigin".into(),
            if co == "use-credentials" { co } else { "" }.into(),
        );
    }
    let mut html = String::from("<link");
    html.push_str(&element_attrs(
        &Mv::from_serialize(Value::Object(link)),
        "link",
        None,
        None,
    ));
    html.push_str("/>");
    Some((key, html))
}
fn preload_items(list: &Value, scoped: bool, out: &mut Vec<(String, String)>) {
    let Some(items) = list.as_array() else { return };
    for c in items {
        let Some(t) = c.get("t").and_then(|t| t.as_str()) else {
            if c.get("s").is_some() {
                preload_items(&c["c"], scoped, out);
            }
            continue;
        };
        if t == "img" && !scoped {
            if let Some(x) = img_preload(&c["p"]) {
                out.push(x);
            }
        }
        if let Some(cc) = c.get("c") {
            preload_items(cc, scoped || t == "noscript" || t == "picture", out);
        }
    }
}

// ---- data ------------------------------------------------------------------------------------------------
fn lookup<'a>(data: &'a Value, path: &[Value]) -> &'a Value {
    let mut v = data;
    for k in path {
        v = match k {
            Value::String(s) => &v[s.as_str()],
            Value::Number(n) => &v[n.as_u64().unwrap_or(0) as usize],
            _ => &Value::Null,
        };
    }
    v
}
/// How JavaScript turns a value into text in a template literal.
fn js_string(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Number(n) => crate::js_number(n.as_f64().unwrap_or(0.0)),
        Value::Bool(b) => b.to_string(),
        Value::Null => "null".into(),
        _ => String::new(),
    }
}
fn has_slot(v: &Value) -> bool {
    match v {
        Value::Object(o) => o.contains_key("$") || o.values().any(has_slot),
        Value::Array(a) => a.iter().any(has_slot),
        _ => false,
    }
}
fn parts(v: &Value) -> Vec<Part> {
    v.as_array()
        .map(|a| {
            a.iter()
                .map(|p| match p {
                    Value::String(s) => Part::Lit(s.clone()),
                    _ => Part::Path(p.as_array().cloned().unwrap_or_default()),
                })
                .collect()
        })
        .unwrap_or_default()
}
fn fill(v: &Value, data: &Value) -> Value {
    match v {
        Value::Object(o) if o.get("$").is_some_and(|p| p.is_array()) => Value::String(
            parts(&o["$"])
                .iter()
                .map(|p| match p {
                    Part::Lit(s) => s.clone(),
                    Part::Path(p) => js_string(lookup(data, p)),
                })
                .collect(),
        ),
        Value::Object(o) if o.contains_key("$o") => {
            let mut m = serde_json::Map::new();
            if let Some(inner) = o["$o"].as_object() {
                for (k, x) in inner {
                    m.insert(k.clone(), fill(x, data));
                }
            }
            Value::Object(m)
        }
        Value::Array(a) => Value::Array(a.iter().map(|x| fill(x, data)).collect()),
        Value::Object(o) => Value::Object(o.iter().map(|(k, x)| (k.clone(), fill(x, data))).collect()),
        _ => v.clone(),
    }
}

// ---- loading: the fixed parts are written once ---------------------------------------------------------
/// A program value with no data in it, as the plain JSON the writer takes.
fn plain(v: &Value) -> Value {
    match v {
        Value::Object(o) if o.contains_key("$o") => {
            let mut m = serde_json::Map::new();
            if let Some(inner) = o["$o"].as_object() {
                for (k, x) in inner {
                    m.insert(k.clone(), plain(x));
                }
            }
            Value::Object(m)
        }
        Value::Array(a) => Value::Array(a.iter().map(plain).collect()),
        Value::Object(o) => Value::Object(o.iter().map(|(k, x)| (k.clone(), plain(x))).collect()),
        _ => v.clone(),
    }
}
fn is_dynamic(n: &Value) -> bool {
    match n {
        Value::Object(o) => {
            o.contains_key("$")
                || o.contains_key("r")
                || o.get("p").is_some_and(has_slot)
                || o.get("h").is_some_and(has_slot)
                || o.get("l").is_some_and(has_slot)
                || o.get("c")
                    .and_then(|c| c.as_array())
                    .is_some_and(|c| c.iter().any(is_dynamic))
        }
        _ => false,
    }
}
/// A group (a component boundary) carries no output: its children belong to the parent's list.
fn is_group(o: &serde_json::Map<String, Value>) -> bool {
    !o.contains_key("t") && !o.contains_key("s") && !o.contains_key("$") && !o.contains_key("r")
}
fn flatten_groups(list: &Value) -> Vec<Value> {
    let mut out = Vec::new();
    for c in list.as_array().into_iter().flatten() {
        if let Value::Object(o) = c {
            if is_group(o) {
                out.extend(flatten_groups(&o["c"]));
                continue;
            }
        }
        out.push(c.clone());
    }
    out
}
fn plain_node(n: &Value) -> Value {
    let mut o = n.as_object().cloned().unwrap_or_default();
    if let Some(p) = o.get("p").cloned() {
        o.insert("p".into(), plain(&p));
    }
    if let Some(c) = o.get("c").cloned() {
        let kids = flatten_groups(&c)
            .iter()
            .map(|x| if x.is_object() { plain_node(x) } else { x.clone() })
            .collect();
        o.insert("c".into(), Value::Array(kids));
    }
    Value::Object(o)
}
/// `split`: write-once styles stay separate nodes, to be settled while the page is written (a page with computed
/// parts or styles that hold data). Without it, a fixed subtree is written once at load, styles and all.
fn build(list: &Value, scoped: bool, split: bool) -> Vec<Ir> {
    let mut out = Vec::new();
    for c in flatten_groups(list) {
        match &c {
            Value::String(s) if !s.is_empty() => out.push(Ir::Text(crate::escape(s))),
            Value::String(_) => {}
            Value::Number(n) => out.push(Ir::Text(crate::js_number(n.as_f64().unwrap_or(0.0)))),
            Value::Object(o) if o.contains_key("$") => out.push(Ir::Slot(parts(&o["$"]))),
            Value::Object(o) if o.contains_key("r") => out.push(Ir::Comp(o["r"].as_u64().unwrap_or(0) as usize)),
            Value::Object(o) if o.contains_key("s") => out.push(Ir::Susp {
                x: o.contains_key("x"),
                kids: build(&o["c"], scoped, split),
            }),
            Value::Object(o) => {
                let tag = o["t"].as_str().unwrap_or("").to_string();
                let inner = scoped || tag == "noscript" || tag == "picture";
                if let (true, false, Some(key)) = (split, is_dynamic(&c), style_key(&c)) {
                    let mut html = String::new();
                    write_node(&plain_node(&c), None, &mut html);
                    out.push(Ir::Style {
                        id: style_id(&key),
                        html,
                    });
                } else if !is_dynamic(&c) && tag != "option" && !(split && has_style(&c)) {
                    let n = plain_node(&c);
                    let mut html = String::new();
                    write_node(&n, None, &mut html);
                    let mut pre = Vec::new();
                    preload_items(&Value::Array(vec![n]), scoped, &mut pre);
                    out.push(Ir::Raw { html, pre });
                } else if !matches!(tag.as_str(), "option" | "select" | "textarea" | "img")
                    && !o.get("p").is_some_and(has_slot)
                    && !o.contains_key("h")
                    && !o.contains_key("l")
                    && !o.contains_key("v")
                {
                    let mut open = String::from("<");
                    open.push_str(&tag);
                    open.push_str(&element_attrs(&Mv::from_serialize(plain(&o["p"])), &tag, None, None));
                    open.push('>');
                    out.push(Ir::Wrap {
                        open,
                        close: format!("</{tag}>"),
                        kids: build(&o["c"], inner, split),
                    });
                } else {
                    out.push(Ir::Elem {
                        kids: build(&o["c"], inner, split),
                        props: o["p"].clone(),
                        void: o.contains_key("v"),
                        h: o.get("h").cloned(),
                        l: o.get("l").cloned(),
                        scoped,
                        tag,
                    });
                }
            }
            _ => {}
        }
    }
    out
}

// emotion (a CSS-in-JS library) writes a component's `<style data-emotion>` only where its class is used first;
// the compiler leaves one at every use. The page keeps the first of each in document order: fixed duplicates are
// dropped at load, and styles with data in them or inside computed parts are settled while the page is written.
fn is_write_once_style(n: &Value) -> bool {
    n.get("t").and_then(|t| t.as_str()) == Some("style") && n.get("p").is_some_and(|p| p.get("data-emotion").is_some())
}
/// A write-once style's identity: its `data-emotion` and its CSS.
fn style_key(n: &Value) -> Option<String> {
    if !is_write_once_style(n) {
        return None;
    }
    let attr = n["p"]["data-emotion"].as_str()?;
    Some(format!(
        "{attr}\u{0}{}",
        n.get("h").and_then(|h| h.as_str()).unwrap_or("")
    ))
}
fn style_id(key: &str) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    key.hash(&mut h);
    h.finish()
}
/// A write-once style with data in it, somewhere in this tree.
fn has_dynamic_style(n: &Value) -> bool {
    (is_write_once_style(n) && is_dynamic(n))
        || n.get("c")
            .and_then(|c| c.as_array())
            .is_some_and(|c| c.iter().any(has_dynamic_style))
}
fn has_style(n: &Value) -> bool {
    is_write_once_style(n)
        || n.get("c")
            .and_then(|c| c.as_array())
            .is_some_and(|c| c.iter().any(has_style))
}
fn once_styles(list: &mut Value, seen: &mut HashSet<String>) {
    let Some(items) = list.as_array_mut() else { return };
    items.retain_mut(|n| {
        if !is_dynamic(n) {
            if let Some(key) = style_key(n) {
                return seen.insert(key);
            }
        }
        if let Some(c) = n.get_mut("c") {
            once_styles(c, seen);
        }
        true
    });
}

fn read_json(path: &Path) -> Result<Value, String> {
    let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
    serde_json::from_str(&text).map_err(|e| format!("{}: {e}", path.display()))
}

fn output(tree: &Value) -> Output {
    Output {
        ir: build(tree, false, true),
    }
}

impl Page {
    /// Loads a page folder: `program.json`, `computed.json` (optional) and `data.json`.
    pub fn load(dir: &Path) -> Result<Page, String> {
        Page::load_with(dir, DEFAULT_MAX_RESULTS)
    }

    /// As `load`, keeping at most `max_results` outputs for each computed part.
    pub fn load_with(dir: &Path, max_results: usize) -> Result<Page, String> {
        let mut program = read_json(&dir.join("program.json"))?;
        once_styles(&mut program, &mut HashSet::new());
        let computed_path = dir.join("computed.json");
        let computed_json = if computed_path.exists() {
            read_json(&computed_path)?
        } else {
            Value::Array(vec![])
        };
        let mut page = Page {
            root: build(
                &program,
                false,
                computed_json.as_array().is_some_and(|c| !c.is_empty())
                    || has_dynamic_style(&serde_json::json!({ "c": program })),
            ),
            computed: Vec::new(),
            max_results: max_results.max(1),
            data: read_json(&dir.join("data.json"))?,
            meta: if dir.join("meta.json").exists() {
                read_json(&dir.join("meta.json"))?
            } else {
                Value::Null
            },
        };
        for c in computed_json.as_array().into_iter().flatten() {
            let deps = c["deps"]
                .as_array()
                .map(|d| d.iter().map(|p| p.as_array().cloned().unwrap_or_default()).collect())
                .unwrap_or_default();
            let mut part = Computed {
                deps,
                results: HashMap::new(),
                order: VecDeque::new(),
                published: HashSet::new(),
            };
            for e in c["entries"].as_array().into_iter().flatten() {
                let key = serde_json::to_string(&e["values"]).unwrap_or_default();
                part.results.insert(key.clone(), output(&e["tree"]));
                part.published.insert(key);
            }
            page.computed.push(part);
        }
        Ok(page)
    }

    /// The key a computed part's output is stored under for this data.
    pub fn key(&self, part: usize, data: &Value) -> String {
        let values: Vec<Value> = self.computed[part]
            .deps
            .iter()
            .map(|p| lookup(data, p).clone())
            .collect();
        serde_json::to_string(&Value::Array(values)).unwrap_or_default()
    }

    /// Stores a computed part's output (its tree, as the compiler writes it) for a key. The outputs the page was
    /// published with are kept as they are; at most `max_results` others are kept, the oldest forgotten first.
    /// Returns false when the key is one the page was published with.
    pub fn store(&mut self, part: usize, key: String, tree: &Value) -> bool {
        let max = self.max_results;
        let Some(c) = self.computed.get_mut(part) else {
            return false;
        };
        if c.published.contains(&key) {
            return false;
        }
        if c.results.insert(key.clone(), output(tree)).is_none() {
            c.order.push_back(key);
        }
        while c.order.len() > max {
            if let Some(oldest) = c.order.pop_front() {
                c.results.remove(&oldest);
            }
        }
        true
    }

    /// The number of computed parts.
    pub fn computed_parts(&self) -> usize {
        self.computed.len()
    }

    fn output(&self, part: usize, data: &Value) -> Result<&Output, Missing> {
        let key = self.key(part, data);
        self.computed[part].results.get(&key).ok_or(Missing { part, key })
    }

    fn collect(&self, list: &[Ir], data: &Value, pre: &mut Vec<(String, String)>) -> Result<(), Missing> {
        for n in list {
            match n {
                Ir::Raw { pre: x, .. } => pre.extend(x.iter().cloned()),
                Ir::Elem {
                    tag,
                    props,
                    kids,
                    scoped,
                    ..
                } => {
                    if tag == "img" && !scoped {
                        if let Some(x) = img_preload(&fill(props, data)) {
                            pre.push(x);
                        }
                    }
                    self.collect(kids, data, pre)?;
                }
                Ir::Susp { kids, .. } | Ir::Wrap { kids, .. } => self.collect(kids, data, pre)?,
                Ir::Comp(i) => self.collect(&self.output(*i, data)?.ir, data, pre)?,
                _ => {}
            }
        }
        Ok(())
    }

    /// Writes a list of siblings. `prev_text` carries across a computed part, whose output joins this list;
    /// `styles` holds the write-once styles already written.
    fn write(
        &self,
        list: &[Ir],
        data: &Value,
        sel: Option<&Mv>,
        out: &mut String,
        styles: &mut HashSet<u64>,
        prev_text: &mut bool,
    ) -> Result<(), Missing> {
        for n in list {
            match n {
                Ir::Raw { html, .. } => {
                    out.push_str(html);
                    *prev_text = false;
                }
                Ir::Style { id, html } => {
                    if styles.insert(*id) {
                        out.push_str(html);
                        *prev_text = false;
                    }
                }
                Ir::Text(t) => {
                    if *prev_text {
                        out.push_str("<!-- -->");
                    }
                    out.push_str(t);
                    *prev_text = true;
                }
                Ir::Slot(parts) => {
                    let s: String = parts
                        .iter()
                        .map(|x| match x {
                            Part::Lit(s) => s.clone(),
                            Part::Path(q) => js_string(lookup(data, q)),
                        })
                        .collect();
                    if s.is_empty() {
                        continue;
                    }
                    if *prev_text {
                        out.push_str("<!-- -->");
                    }
                    out.push_str(&crate::escape(&s));
                    *prev_text = true;
                }
                Ir::Wrap { open, close, kids } => {
                    out.push_str(open);
                    self.write(kids, data, sel, out, styles, &mut false)?;
                    out.push_str(close);
                    *prev_text = false;
                }
                Ir::Susp { x, kids } => {
                    out.push_str(if *x {
                        "<!--$!--><template></template>"
                    } else {
                        "<!--$-->"
                    });
                    self.write(kids, data, sel, out, styles, &mut false)?;
                    out.push_str("<!--/$-->");
                    *prev_text = false;
                }
                Ir::Comp(i) => {
                    let e = self.output(*i, data)?;
                    self.write(&e.ir, data, sel, out, styles, prev_text)?;
                }
                Ir::Elem {
                    tag,
                    props,
                    kids,
                    void,
                    h,
                    l,
                    ..
                } => {
                    let props = fill(props, data);
                    let h = h.as_ref().map(|h| js_string(&fill(h, data)));
                    let l = l.as_ref().map(|l| js_string(&fill(l, data)));
                    if tag == "style" {
                        if let Some(attr) = props.get("data-emotion").and_then(|a| a.as_str()) {
                            if !styles.insert(style_id(&format!("{attr}\u{0}{}", h.as_deref().unwrap_or("")))) {
                                continue;
                            }
                        }
                    }
                    let filled = Mv::from_serialize(props);
                    let mut result = Ok(());
                    open_close(tag, &filled, *void, h.as_deref(), l.as_deref(), sel, out, |sel, out| {
                        result = self.write(kids, data, sel, out, styles, &mut false);
                    });
                    result?;
                    *prev_text = false;
                }
            }
        }
        Ok(())
    }

    /// The page's HTML for this data, as React's `renderToString` writes it, or the computed part that has no
    /// output for this data yet.
    pub fn render(&self, data: &Value) -> Result<String, Missing> {
        let mut pre = Vec::new();
        self.collect(&self.root, data, &mut pre)?;
        let mut out = String::with_capacity(64 << 10);
        let mut seen: Vec<&str> = Vec::new();
        for (key, link) in &pre {
            if !seen.contains(&key.as_str()) {
                seen.push(key);
                out.push_str(link);
            }
        }
        self.write(&self.root, data, None, &mut out, &mut HashSet::new(), &mut false)?;
        Ok(out)
    }
}
