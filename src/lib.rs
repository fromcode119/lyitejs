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

use minijinja::value::{Kwargs, Value, ValueKind};
use minijinja::{AutoEscape, Environment, ErrorKind, Output, State};
use serde::Serialize;
use std::fs;
use std::path::Path;

pub use minijinja::Error;

/// Escapes text exactly as React does for text content and attribute values.
pub fn escape(text: &str) -> String {
    let mut escaped = String::with_capacity(text.len() + 16);
    for ch in text.chars() {
        match ch {
            '&' => escaped.push_str("&amp;"),
            '<' => escaped.push_str("&lt;"),
            '>' => escaped.push_str("&gt;"),
            '"' => escaped.push_str("&quot;"),
            '\'' => escaped.push_str("&#x27;"),
            _ => escaped.push(ch),
        }
    }
    escaped
}

/// Formats a number the way JavaScript's `String(number)` does, which is what React prints.
pub fn js_number(value: f64) -> String {
    if value.is_nan() {
        return "NaN".into();
    }
    if value.is_infinite() {
        return if value > 0.0 { "Infinity".into() } else { "-Infinity".into() };
    }
    if value == 0.0 {
        return "0".into();
    }
    let magnitude = value.abs();
    if magnitude >= 1e21 || magnitude < 1e-6 {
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
pub fn compact(source: &str) -> String {
    source.lines().map(str::trim_start).collect()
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

/// A set of templates ready to render. Cheap to share between threads.
pub struct Renderer {
    env: Environment<'static>,
}

impl Renderer {
    pub fn builder() -> RendererBuilder {
        RendererBuilder::new()
    }

    /// Renders one template with the given data.
    pub fn render<S: Serialize>(&self, template: &str, data: S) -> Result<String, Error> {
        self.env.get_template(template)?.render(Value::from_serialize(&data))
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
        self.env.add_template_owned(name.to_string(), compact(source))?;
        Ok(self)
    }

    /// Adds every file under `dir`, named by its path relative to `dir` with `/` separators.
    pub fn templates_dir(mut self, dir: impl AsRef<Path>) -> Result<Self, Error> {
        let root = dir.as_ref().to_path_buf();
        self.load_dir(&root, &root)?;
        Ok(self)
    }

    fn load_dir(&mut self, root: &Path, dir: &Path) -> Result<(), Error> {
        let io = |error: std::io::Error| Error::new(ErrorKind::InvalidOperation, format!("{}: {error}", dir.display()));
        for entry in fs::read_dir(dir).map_err(io)? {
            let path = entry.map_err(io)?.path();
            if path.is_dir() {
                self.load_dir(root, &path)?;
                continue;
            }
            let name = path.strip_prefix(root).unwrap_or(&path).to_string_lossy().replace('\\', "/");
            let source = fs::read_to_string(&path).map_err(io)?;
            self.env.add_template_owned(name, compact(&source))?;
        }
        Ok(())
    }

    /// Picks the entry for `locale` out of values stored per language: `title | localized`.
    pub fn locale(mut self, locale: &str) -> Self {
        let locale = locale.to_string();
        self.env.add_filter("localized", move |value: Value| -> Value {
            if value.kind() == ValueKind::Map {
                value.get_attr(&locale).unwrap_or(Value::UNDEFINED)
            } else {
                value
            }
        });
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
