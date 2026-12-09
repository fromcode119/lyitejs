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
    /// Whether the entry answers a JSON object (`{ html, status, redirect }`) and not the page's HTML.
    page: bool,
    /// The path the app is served under (`/docs`), or empty at the root: its Vite `base`.
    prefix: String,
    /// `index.html` as the browser build wrote it.
    shell: String,
    /// Where the mount element's opening tag ends (after its `>`), and where its closing tag starts.
    open_end: usize,
    close: usize,
    /// Where `</head>` starts, and the span of the document's own `<title>`.
    head_close: Option<usize>,
    title: Option<(usize, usize)>,
}

/// What a page that rendered is answered with.
pub struct Rendered {
    pub html: String,
    pub status: u16,
    /// Where the page sends the visitor instead, with the status that says how.
    pub redirect: Option<String>,
}

/// The `<title>`, `<meta>` and `<link>` elements React writes at the start of a render for the ones a component
/// rendered (the browser build moves them into `<head>`): they, and what follows them.
fn split_hoisted(html: &str) -> (&str, &str) {
    let mut at = 0;
    loop {
        let rest = &html[at..];
        let end = if rest.starts_with("<title>") {
            rest.find("</title>").map(|n| n + "</title>".len())
        } else if rest.starts_with("<meta ") || rest.starts_with("<link ") {
            rest.find("/>").map(|n| n + 2)
        } else {
            None
        };
        match end {
            Some(n) => at += n,
            None => return html.split_at(at),
        }
    }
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
        let page = found.get("result").and_then(|r| r.as_str()) == Some("page");
        // The React the app was built with writes `useId` ids its own way (`:R1:`, `«R1»`, `_R_1_`).
        if let Some(version) = found.get("react").and_then(|v| v.as_str()) {
            crate::logic::render::set_react_version(version);
        }
        let base = found.get("base").and_then(|b| b.as_str()).unwrap_or("/");
        let client = out.join("client");
        let mut shell = read(&client.join("index.html"))?;
        // A relative base (`./`) writes `./assets/x.js` into the document, which only a page at the root can load;
        // the files are served from the root, so that is where the document names them.
        if base.is_empty() || base.starts_with('.') {
            for attribute in ["src", "href"] {
                shell = shell.replace(&format!("{attribute}=\"./"), &format!("{attribute}=\"/"));
            }
        }
        let prefix = if base.starts_with('/') {
            base.trim_end_matches('/').to_string()
        } else {
            String::new()
        };
        let (open_start, open_end, close) = mount_range(&shell, mount).ok_or_else(|| {
            format!(
                "the built index.html has no element with id=\"{mount}\" to put the page in: the app mounts into it"
            )
        })?;
        let _ = open_start;
        let title = shell
            .find("<title>")
            .and_then(|a| shell[a..].find("</title>").map(|n| (a, a + n + "</title>".len())));
        Ok(Site {
            client,
            entry,
            page,
            prefix,
            head_close: shell.find("</head>"),
            title,
            shell,
            open_end,
            close,
        })
    }

    /// Whether the entry answers a JSON object and not HTML.
    pub fn answers_page(&self) -> bool {
        self.page
    }

    /// The request path without the app's base, or `None` when it is outside the app.
    pub fn inside(&self, path: &str) -> Option<String> {
        if self.prefix.is_empty() {
            return Some(path.to_string());
        }
        let rest = path.strip_prefix(&self.prefix)?;
        match rest {
            "" => Some("/".into()),
            r if r.starts_with('/') => Some(r.to_string()),
            _ => None,
        }
    }

    /// What the entry answered: its HTML, or the JSON object a page entry answers.
    pub fn rendered(&self, answer: String) -> Result<Rendered, String> {
        if !self.page {
            return Ok(Rendered {
                html: answer,
                status: 200,
                redirect: None,
            });
        }
        let json: serde_json::Value =
            serde_json::from_str(&answer).map_err(|e| format!("the entry's answer is not JSON: {e}"))?;
        let status = json.get("status").and_then(|s| s.as_u64()).map_or(200, |s| s as u16);
        Ok(Rendered {
            html: json.get("html").and_then(|h| h.as_str()).unwrap_or("").to_string(),
            status,
            redirect: json.get("redirect").and_then(|r| r.as_str()).map(str::to_string),
        })
    }

    /// The server bundle's export that renders a page.
    pub fn entry(&self) -> &str {
        &self.entry
    }

    /// The app's document with the page in it. The elements a component rendered for the head (`<title>`, `<meta>`,
    /// `<link>`) are moved into it, and a `<title>` replaces the document's own. With no page, the document as the
    /// browser build wrote it.
    pub fn document(&self, page: Option<&str>) -> String {
        let Some(page) = page else {
            return self.shell.clone();
        };
        let (hoisted, body) = split_hoisted(page);
        let mut edits: Vec<(usize, usize, &str)> = Vec::new();
        if !hoisted.is_empty() {
            if let Some(head_close) = self.head_close {
                if let (true, Some((from, to))) = (hoisted.starts_with("<title>"), self.title) {
                    edits.push((from, to, ""));
                }
                edits.push((head_close, head_close, hoisted));
            }
        }
        let body = if edits.is_empty() && !hoisted.is_empty() {
            page
        } else {
            body
        };
        edits.push((self.open_end - 1, self.open_end, " data-lyite>"));
        edits.push((self.open_end, self.close, body));
        edits.sort_by_key(|e| (e.0, e.1));
        let mut out = String::with_capacity(self.shell.len() + page.len() + 16);
        let mut at = 0;
        for (from, to, text) in edits {
            out.push_str(&self.shell[at..from]);
            out.push_str(text);
            at = to;
        }
        out.push_str(&self.shell[at..]);
        out
    }

    /// Whether the last segment of a request path names a file (`/logo.svg`) and not a page of the app.
    pub fn is_file_path(&self, path: &str) -> bool {
        path.rsplit('/').next().is_some_and(|last| last.contains('.'))
    }

    /// A file of the browser build, when the request path names one. `index.html` is the document, not a file.
    pub fn file(&self, path: &str) -> Option<File> {
        let path = self.inside(path)?;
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

#[cfg(test)]
mod tests {
    use super::split_hoisted;

    #[test]
    fn the_head_elements_react_writes_first_are_split_from_the_page() {
        let (head, body) = split_hoisted(
            r#"<title>A &amp; B</title><meta name="d" content="x"/><link rel="c" href="/"/><div><title>no</title></div>"#,
        );
        assert_eq!(
            head,
            r#"<title>A &amp; B</title><meta name="d" content="x"/><link rel="c" href="/"/>"#
        );
        assert_eq!(body, "<div><title>no</title></div>");
        assert_eq!(split_hoisted("<div></div>"), ("", "<div></div>"));
    }
}
