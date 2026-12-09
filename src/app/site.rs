//! What a served app is made of: its own `index.html` with the rendered page in it, and the files its browser build
//! wrote.

use super::OUT;
use std::path::{Component, Path, PathBuf};

/// A file of the browser build, ready to send.
pub struct File {
    pub bytes: Vec<u8>,
    pub kind: &'static str,
    pub cache: &'static str,
}

pub struct Site {
    client: PathBuf,
    entry: String,
    /// `index.html` up to and including the opening tag of the element the app mounts into (marked, so the browser
    /// build hydrates what is inside), and from its closing tag on.
    before: String,
    after: String,
    /// `index.html` as the browser build wrote it: what a page that cannot be rendered is answered with.
    empty: String,
}

fn field<'a>(app: &'a serde_json::Value, name: &str) -> Result<&'a str, String> {
    app.get(name)
        .and_then(|v| v.as_str())
        .ok_or_else(|| format!("{OUT}/app.json has no \"{name}\": build the app again"))
}

/// Where the element with `id` opens and where it closes: the byte after its `>`, and the byte its closing tag
/// starts at. An element inside it of the same name is counted past.
fn mount_range(html: &str, id: &str) -> Option<(usize, usize, usize)> {
    let at = ["\"", "'"].iter().find_map(|q| html.find(&format!("id={q}{id}{q}")))?;
    let open_start = html[..at].rfind('<')?;
    let open_end = at + html[at..].find('>')? + 1;
    let tag: String = html[open_start + 1..]
        .chars()
        .take_while(|c| c.is_ascii_alphanumeric())
        .collect();
    let (open, close) = (format!("<{tag}"), format!("</{tag}"));
    let (mut depth, mut i) = (1usize, open_end);
    while i < html.len() {
        let next_close = html[i..].find(&close)? + i;
        let next_open = html[i..].find(&open).map(|n| n + i).filter(|n| *n < next_close);
        match next_open {
            Some(n) => {
                depth += 1;
                i = n + open.len();
            }
            None => {
                depth -= 1;
                if depth == 0 {
                    return Some((open_start, open_end, next_close));
                }
                i = next_close + close.len();
            }
        }
    }
    None
}

impl Site {
    /// Reads what `lyite build` wrote under `<app>/.lyite`.
    pub fn load(app: &Path) -> Result<Site, String> {
        let out = app.join(OUT);
        let read = |file: &Path| std::fs::read_to_string(file).map_err(|e| format!("{}: {e}", file.display()));
        let found: serde_json::Value =
            serde_json::from_str(&read(&out.join("app.json"))?).map_err(|e| format!("{OUT}/app.json: {e}"))?;
        let (mount, entry) = (field(&found, "mount")?, field(&found, "entry")?.to_string());
        let client = out.join("client");
        let html = read(&client.join("index.html"))?;
        let (open_start, open_end, close) = mount_range(&html, mount).ok_or_else(|| {
            format!(
                "the built index.html has no element with id=\"{mount}\" to put the page in: the app mounts into it"
            )
        })?;
        let mut before = html[..open_end - 1].to_string();
        // The tag's `>` comes after the mark; the tag was `<div id="root">`, and is now `<div id="root" data-lyite>`.
        let _ = open_start;
        before.push_str(" data-lyite>");
        Ok(Site {
            client,
            entry,
            before,
            after: html[close..].to_string(),
            empty: html,
        })
    }

    /// The server bundle's export that renders a page.
    pub fn entry(&self) -> &str {
        &self.entry
    }

    /// The app's document with the page in it, or as the browser build wrote it when there is no page.
    pub fn document(&self, page: Option<&str>) -> String {
        match page {
            Some(page) => {
                let mut out = String::with_capacity(self.before.len() + page.len() + self.after.len());
                out.push_str(&self.before);
                out.push_str(page);
                out.push_str(&self.after);
                out
            }
            None => self.empty.clone(),
        }
    }

    /// Whether the last segment of a request path names a file (`/logo.svg`) and not a page of the app.
    pub fn is_file_path(&self, path: &str) -> bool {
        path.rsplit('/').next().is_some_and(|last| last.contains('.'))
    }

    /// A file of the browser build, when the request path names one. `index.html` is the document, not a file.
    pub fn file(&self, path: &str) -> Option<File> {
        let relative = Path::new(path.trim_start_matches('/'));
        let safe = relative
            .components()
            .all(|c| matches!(c, Component::Normal(name) if !name.to_string_lossy().starts_with('.')));
        if !safe || relative.as_os_str().is_empty() || relative == Path::new("index.html") {
            return None;
        }
        let file = self.client.join(relative);
        if !file.is_file() {
            return None;
        }
        let bytes = std::fs::read(&file).ok()?;
        // A name that carries the content's hash never changes: the browser keeps it for good.
        let hashed = relative.starts_with("assets");
        Some(File {
            bytes,
            kind: content_type(&file),
            cache: if hashed {
                "public, max-age=31536000, immutable"
            } else {
                "no-cache"
            },
        })
    }
}

fn content_type(file: &Path) -> &'static str {
    match file.extension().and_then(|e| e.to_str()).unwrap_or("") {
        "html" => "text/html; charset=utf-8",
        "js" | "mjs" => "text/javascript; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "json" | "map" => "application/json",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "avif" => "image/avif",
        "ico" => "image/x-icon",
        "woff" => "font/woff",
        "woff2" => "font/woff2",
        "ttf" => "font/ttf",
        "otf" => "font/otf",
        "txt" => "text/plain; charset=utf-8",
        "xml" => "application/xml",
        "webmanifest" => "application/manifest+json",
        "wasm" => "application/wasm",
        "mp4" => "video/mp4",
        "webm" => "video/webm",
        "mp3" => "audio/mpeg",
        "pdf" => "application/pdf",
        _ => "application/octet-stream",
    }
}
