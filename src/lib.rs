//! Lyite renders HTML on the server from templates, byte for byte the way React's `renderToString`
//! writes it, so React can hydrate the page in the browser. No JavaScript runs on the server.
//!
//! ```
//! let renderer = lyite::Renderer::builder()
//!     .template("hello.html", "<h1>\n  Hello, {{ name }}\n</h1>")
//!     .unwrap()
//!     .build();
//! let html = renderer.render("hello.html", serde_json::json!({ "name": "Tom & Jerry" })).unwrap();
//! assert_eq!(html, "<h1>Hello, Tom &amp; Jerry</h1>");
//! ```

pub mod alloc;
pub mod app;
pub mod confine;
pub mod fetch;
pub mod frozen;
pub mod logic;
pub mod parent;
pub mod program;
pub mod react;
pub mod report;
pub mod server;
pub mod text;
pub mod translator;

use minijinja::value::{Kwargs, Rest, Value, ValueKind};
use minijinja::{AutoEscape, Environment, ErrorKind, Output, State};
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;
use std::sync::{Arc, Mutex};

pub use minijinja::Error;

/// Every error in the chain, outermost first: an include wraps the error of the template it included,
/// and the useful line is usually the innermost one.
fn chain(error: &Error) -> Vec<&Error> {
    let mut errors = vec![error];
    let mut current: &dyn std::error::Error = error;
    while let Some(next) = current.source() {
        match next.downcast_ref::<Error>() {
            Some(inner) => errors.push(inner),
            None => break,
        }
        current = next;
    }
    errors
}

/// The error and each error it wraps, with template names and lines: what a person reading a log needs.
pub fn describe(error: &Error) -> String {
    chain(error)
        .iter()
        .map(|e| match (e.name(), e.line()) {
            (Some(name), Some(line)) => format!("{} ({name}:{line})", e.detail().unwrap_or(&e.kind().to_string())),
            _ => e.detail().map(str::to_string).unwrap_or_else(|| e.kind().to_string()),
        })
        .collect::<Vec<_>>()
        .join(" <- ")
}

/// Whether the render stopped because a template it needs does not exist (or declined the case), at
/// any depth of includes.
pub fn is_missing_template(error: &Error) -> bool {
    chain(error).iter().any(|e| e.kind() == ErrorKind::TemplateNotFound)
}

/// Escapes text exactly as React does for text content and attribute values.
pub fn escape(text: &str) -> String {
    let mut escaped = String::with_capacity(text.len() + 16);
    // Copy the runs between the five special bytes whole; all five are ASCII, so every cut is a char boundary.
    let mut from = 0;
    for (i, b) in text.bytes().enumerate() {
        let entity = match b {
            b'&' => "&amp;",
            b'<' => "&lt;",
            b'>' => "&gt;",
            b'"' => "&quot;",
            b'\'' => "&#x27;",
            _ => continue,
        };
        escaped.push_str(&text[from..i]);
        escaped.push_str(entity);
        from = i + 1;
    }
    escaped.push_str(&text[from..]);
    escaped
}

/// Formats a number the way JavaScript's `String(number)` does, which is what React prints.
pub fn js_number(value: f64) -> String {
    if value.is_nan() {
        return "NaN".into();
    }
    if value.is_infinite() {
        return if value > 0.0 {
            "Infinity".into()
        } else {
            "-Infinity".into()
        };
    }
    if value == 0.0 {
        return "0".into();
    }
    let mut buf = [0u8; 20];
    if let Some(t) = crate::logic::whole_text(value, &mut buf) {
        return t.into();
    }
    let magnitude = value.abs();
    if !(1e-6..1e21).contains(&magnitude) {
        let text = format!("{value:e}");
        return match text.split_once('e') {
            Some((mantissa, exponent)) if !exponent.starts_with('-') => format!("{mantissa}e+{exponent}"),
            _ => text,
        };
    }
    format!("{value}")
}

/// Template sources are written indented over many lines for people; that whitespace is not markup.
/// Each line loses its leading indentation and the lines are joined, so a space that matters is written
/// explicitly inside a line.
///
/// What sits between `{% raw %}` and `{% endraw %}` is kept byte for byte: raw text is text, line breaks
/// included (a stylesheet, a preformatted block).
pub fn compact(source: &str) -> String {
    let mut out = String::with_capacity(source.len());
    let mut rest = source;
    while let Some((start, open_len)) = find_tag(rest, "raw") {
        out.push_str(&compact_lines(&rest[..start]));
        let body_from = start + open_len;
        match find_tag(&rest[body_from..], "endraw") {
            Some((end, close_len)) => {
                out.push_str(&rest[start..body_from + end + close_len]);
                rest = &rest[body_from + end + close_len..];
            }
            None => {
                out.push_str(&rest[start..]);
                return out;
            }
        }
    }
    out.push_str(&compact_lines(rest));
    out
}

fn compact_lines(source: &str) -> String {
    source.lines().map(str::trim_start).collect()
}

/// Where the block tag `{% name %}` (with optional `-` trims and spacing) starts, and its length.
fn find_tag(source: &str, name: &str) -> Option<(usize, usize)> {
    let mut from = 0;
    while let Some(at) = source[from..].find("{%") {
        let start = from + at;
        let end = source[start..].find("%}")? + start + 2;
        let inner = source[start + 2..end - 2].trim_matches(|c: char| c == '-' || c == '+' || c.is_whitespace());
        if inner == name {
            return Some((start, end - start));
        }
        from = start + 2;
    }
    None
}

/// `encodeURIComponent`.
pub fn encode_uri_component(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || b"-_.!~*'()".contains(&byte) {
            out.push(byte as char);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

fn write_value(out: &mut Output, state: &State, value: &Value) -> Result<(), Error> {
    let fail = |_| Error::new(ErrorKind::WriteFailure, "write failed");
    if value.is_undefined() || value.is_none() {
        return Ok(());
    }
    if value.kind() == ValueKind::Number {
        let text = value.to_string();
        let is_integer = text.bytes().all(|b| b.is_ascii_digit() || b == b'-');
        if !is_integer {
            if let Ok(number) = f64::try_from(value.clone()) {
                return out.write_str(&js_number(number)).map_err(fail);
            }
        }
        return out.write_str(&text).map_err(fail);
    }
    if value.is_safe() || state.auto_escape() == AutoEscape::None {
        return write!(out, "{value}").map_err(fail);
    }
    out.write_str(&escape(&value.to_string())).map_err(fail)
}

/// Files `templates_dir` loads; anything else in the directory (notes, data, sockets) is left alone.
pub const TEMPLATE_EXTENSIONS: &[&str] = &["html", "htm", "svg", "xml", "txt", "jinja", "j2"];

/// Enough for pages many times larger than a typical storefront page.
pub const DEFAULT_FUEL: u64 = 50_000_000;

/// One render and what it used.
#[derive(Debug, serde::Serialize)]
pub struct Report {
    pub html: String,
    /// Every template the render went through, the entry template included.
    pub templates: Vec<String>,
    /// For each tracked top-level key, the paths read under it.
    pub reads: BTreeMap<String, Vec<String>>,
}

/// A set of templates ready to render. Cheap to share between threads.
pub struct Renderer {
    env: Environment<'static>,
}

impl Renderer {
    pub fn builder() -> RendererBuilder {
        RendererBuilder::new()
    }

    /// How many templates are loaded.
    pub fn template_count(&self) -> usize {
        self.env.templates().count()
    }

    /// Renders `template` and reports which templates it used and which paths it read under each key
    /// named in `track`. `data` must be a JSON object.
    pub fn render_report(&self, template: &str, data: serde_json::Value, track: &[String]) -> Result<Report, Error> {
        self.render_report_with(template, data, Vec::new(), track)
    }

    /// As [`Renderer::render_report`], with values kept between renders (`shared`) placed under their
    /// keys beside `data`, so a large value that rarely changes is not sent and parsed with every render.
    /// A shared key replaces a key of the same name in `data`.
    pub fn render_report_with(
        &self,
        template: &str,
        data: serde_json::Value,
        shared: Vec<(String, Arc<serde_json::Value>)>,
        track: &[String],
    ) -> Result<Report, Error> {
        let shared = shared
            .into_iter()
            .map(|(key, value)| (key, Arc::new(frozen::Frozen::from_value(&value))))
            .collect();
        let report = self.render_report_frozen(template, data, shared, track);
        // The values made for this render are gone: so are the strings only they shared.
        frozen::forget_unused();
        report
    }

    /// As [`Renderer::render_report_with`], with the shared values kept as [`frozen::Frozen`]: templates read
    /// them where they are, so a render makes no copy of them.
    pub fn render_report_frozen(
        &self,
        template: &str,
        data: serde_json::Value,
        shared: Vec<(String, Arc<frozen::Frozen>)>,
        track: &[String],
    ) -> Result<Report, Error> {
        let serde_json::Value::Object(map) = data else {
            return Err(Error::new(ErrorKind::InvalidOperation, "render data must be an object"));
        };
        let mut logs: BTreeMap<String, Arc<Mutex<BTreeSet<String>>>> = BTreeMap::new();
        let mut log_for = |key: &str| -> Option<Arc<Mutex<BTreeSet<String>>>> {
            track.iter().any(|t| t == key).then(|| {
                let log = Arc::new(Mutex::new(BTreeSet::new()));
                logs.insert(key.to_string(), log.clone());
                log
            })
        };
        let shared_keys: BTreeSet<String> = shared.iter().map(|(key, _)| key.clone()).collect();
        let mut context: Vec<(String, Value)> = Vec::new();
        for (key, value) in map {
            if shared_keys.contains(&key) {
                continue;
            }
            let value = match log_for(&key) {
                Some(log) => Value::from_object(report::Tracked::new(Arc::new(value), log)),
                None => Value::from_serialize(&value),
            };
            context.push((key, value));
        }
        for (key, value) in shared {
            let value = value.value(log_for(&key));
            context.push((key, value));
        }
        let context = Value::from_iter(context);
        let compiled = self.env.get_template(template)?;
        text::begin_render();
        let (html, templates) = report::collect_used(|| compiled.render(context));
        let reads = logs
            .into_iter()
            .map(|(key, log)| {
                (
                    key,
                    log.lock().map(|set| set.iter().cloned().collect()).unwrap_or_default(),
                )
            })
            .collect();
        Ok(Report {
            html: html?,
            templates: templates.into_iter().collect(),
            reads,
        })
    }

    /// Renders one template with the given data.
    pub fn render<S: Serialize>(&self, template: &str, data: S) -> Result<String, Error> {
        let compiled = self.env.get_template(template)?;
        text::begin_render();
        compiled.render(Value::from_serialize(&data))
    }
}

/// Collects templates and filters, then builds a [`Renderer`].
pub struct RendererBuilder {
    env: Environment<'static>,
}

impl RendererBuilder {
    fn new() -> Self {
        let mut env = Environment::new();
        env.set_auto_escape_callback(|_| AutoEscape::Html);
        env.set_formatter(write_value);
        env.add_function("attrs", |props: Value, kwargs: Kwargs| -> Result<Value, Error> {
            let tag: Option<String> = kwargs.get("tag")?;
            let select: Option<Value> = kwargs.get("select")?;
            let label: Option<String> = kwargs.get("label")?;
            kwargs.assert_all_used()?;
            let html = match tag {
                Some(tag) => react::element_attrs(&props, &tag, select.as_ref(), label.as_deref()),
                None => react::attrs(&props),
            };
            Ok(Value::from_safe_string(html))
        });
        env.add_function(report::USED_FUNCTION, report::record_used);
        env.add_function("select_value", |props: Value| react::select_value(&props));
        env.add_function("textarea_content", |props: Value| {
            Value::from_safe_string(react::textarea_content(&props))
        });
        env.add_function("css", |style: Value| Value::from_safe_string(react::css(&style)));
        env.add_function("text", |children: Rest<Value>| {
            Value::from_safe_string(react::text(&children))
        });
        env.add_filter("json_script", |value: Value| {
            Value::from_safe_string(react::json_script(&value))
        });
        // The page's language comes from `locale` in the data of each render.
        env.add_filter("localized", |state: &State, value: Value| -> Value {
            if value.kind() != ValueKind::Map {
                return value;
            }
            let locale = state
                .lookup("locale")
                .and_then(|l| l.as_str().map(str::to_string))
                .unwrap_or_default();
            value.get_attr(&locale).unwrap_or(Value::UNDEFINED)
        });
        // JavaScript string semantics, and output a component library writes once per page.
        env.add_function("once", text::once);
        // A case these templates do not handle: the render stops as if a template were missing, so the
        // caller renders the page another way instead of printing something different.
        env.add_function("fallback", |reason: String| -> Result<Value, Error> {
            Err(Error::new(
                ErrorKind::TemplateNotFound,
                format!("not handled by templates: {reason}"),
            ))
        });
        env.add_filter("js_split", |value: String, pattern: String| {
            text::js_split(&value, &pattern)
        });
        env.add_filter("js_replace", |value: String, pattern: String, replacement: String| {
            text::js_replace(&value, &pattern, &replacement)
        });
        env.set_fuel(Some(DEFAULT_FUEL));
        env.add_filter("uri_component", |text: String| encode_uri_component(&text));
        env.add_filter("fixed", |value: f64, decimals: usize| format!("{value:.decimals$}"));
        // Named placeholders in a translated sentence: "Hi {{name}}" | fill(name=user.name).
        env.add_filter("fill", |text: String, kwargs: Kwargs| -> Result<String, Error> {
            let mut out = text;
            for key in kwargs.args() {
                let value: Value = kwargs.get(key)?;
                out = out.replace(&format!("{{{{{key}}}}}"), &value.to_string());
            }
            Ok(out)
        });
        RendererBuilder { env }
    }

    /// Adds one template from source.
    pub fn template(mut self, name: &str, source: &str) -> Result<Self, Error> {
        self.env
            .add_template_owned(name.to_string(), report::with_marker(name, compact(source)))?;
        Ok(self)
    }

    /// Adds every file under `dir`, named by its path relative to `dir` with `/` separators.
    pub fn templates_dir(self, dir: impl AsRef<Path>) -> Result<Self, Error> {
        self.templates_dir_as("", dir)
    }

    /// Adds every file under `dir` under a name prefix, so several packages can bring templates without
    /// colliding: `templates_dir_as("plugins/shop", dir)` makes `dir/card.html` the template `plugins/shop/card.html`.
    pub fn templates_dir_as(mut self, prefix: &str, dir: impl AsRef<Path>) -> Result<Self, Error> {
        let prefix = prefix.trim_matches('/').to_string();
        if prefix.split('/').any(|part| part == ".." || part == ".") {
            return Err(Error::new(
                ErrorKind::InvalidOperation,
                format!("template prefix may not contain . or ..: {prefix}"),
            ));
        }
        let root = dir.as_ref().to_path_buf();
        self.load_dir(&prefix, &root, &root)?;
        Ok(self)
    }

    fn load_dir(&mut self, prefix: &str, root: &Path, dir: &Path) -> Result<(), Error> {
        let io = |error: std::io::Error| Error::new(ErrorKind::InvalidOperation, format!("{}: {error}", dir.display()));
        for entry in fs::read_dir(dir).map_err(io)? {
            let path = entry.map_err(io)?.path();
            if path
                .file_name()
                .is_some_and(|name| name.to_string_lossy().starts_with('.'))
            {
                continue;
            }
            if path.is_dir() {
                self.load_dir(prefix, root, &path)?;
                continue;
            }
            let is_template = path
                .extension()
                .is_some_and(|ext| TEMPLATE_EXTENSIONS.contains(&ext.to_string_lossy().as_ref()));
            if !path.is_file() || !is_template {
                continue;
            }
            let relative = path
                .strip_prefix(root)
                .unwrap_or(&path)
                .to_string_lossy()
                .replace('\\', "/");
            let name = if prefix.is_empty() {
                relative
            } else {
                format!("{prefix}/{relative}")
            };
            let source = fs::read_to_string(&path).map_err(io)?;
            let source = report::with_marker(&name, compact(&source));
            self.env.add_template_owned(name, source)?;
        }
        Ok(())
    }

    /// The most work one render may do before it stops with an error, so a template that loops
    /// without end cannot hold a process. `None` removes the limit.
    pub fn fuel(mut self, fuel: Option<u64>) -> Self {
        self.env.set_fuel(fuel);
        self
    }

    /// The underlying environment, for adding the project's own filters and functions.
    pub fn environment(&mut self) -> &mut Environment<'static> {
        &mut self.env
    }

    pub fn build(self) -> Renderer {
        Renderer { env: self.env }
    }
}
