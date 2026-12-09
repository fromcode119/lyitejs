//! What an ordinary React app already says about itself, and what the build needs written from it, under
//! `<app>/.lyite/`. Three things are read and none is asked for:
//!
//! - `index.html`: the client entry (`<script type="module" src>`) and the element it mounts into;
//! - the client entry: the `render(<Tree />)` call. The tree is what the server renders too, with the browser
//!   router swapped for the server one at the request's URL;
//! - `lyite.json`: optional, for an app that keeps its server render somewhere else.
//!
//! An app that already has a server entry (Vite's own SSR guide: `export function render(url)`) is used as it is.
//! Written: `entry.tsx` (the server entry, when the app has none), `build.json` (the build file the translation
//! reads), `app.json` (what the server needs), `ssr.json`, `tsconfig.json`, the router shim, and the Vite configs
//! and hydration shim.

use oxc_ast::ast::*;
use oxc_ast_visit::{walk, Visit};
use oxc_span::{GetSpan, Span};
use regex::Regex;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};

use crate::translator::store::Store;

use super::OUT;

/// What the server needs to know of the app.
#[derive(Debug, Clone)]
pub struct AppFile {
    /// The id of the element the client mounts into.
    pub mount: String,
    /// The server bundle's export that renders a page, called with the request's URL.
    pub entry: String,
    /// Where the server entry came from: `app` or `generated`.
    pub source: &'static str,
    /// What the entry answers: the page's HTML (`html`), or an object `{ html, status, redirect }` (`page`).
    pub result: &'static str,
    /// The version of React the app has installed, which decides how the server writes `useId` ids.
    pub react: Option<String>,
}

pub struct Prepared {
    pub app: AppFile,
}

const SERVER_ENTRIES: [&str; 4] = ["entry-server", "entry.server", "server-entry", "server"];
const EXTENSIONS: [&str; 4] = [".tsx", ".ts", ".jsx", ".js"];

const ROUTER_SHIM: &str = include_str!("router-shim.ts.in");
const VITE_FILES: [(&str, &str); 4] = [
    ("vite.client.ts", include_str!("vite/vite.client.ts")),
    ("vite.ssr.ts", include_str!("vite/vite.ssr.ts")),
    ("vite.ref.ts", include_str!("vite/vite.ref.ts")),
    ("hydrate.ts", include_str!("vite/hydrate.ts")),
];

/// The module the server build gives an app in place of `react-router` (and `react-router-dom`).
pub fn router_shim(pkg: &str, server_pkg: &str) -> String {
    ROUTER_SHIM.replace("@@PKG@@", pkg).replace("@@SERVER@@", server_pkg)
}

fn slash(p: &Path) -> String {
    p.to_string_lossy().replace('\\', "/")
}

/// `lyite.json`: optional.
fn read_config(dir: &Path) -> Result<Value, String> {
    let file = dir.join("lyite.json");
    if !file.exists() {
        return Ok(json!({}));
    }
    let text = std::fs::read_to_string(&file).map_err(|e| format!("{}: {e}", file.display()))?;
    let c: Value = serde_json::from_str(&text).map_err(|e| format!("{}: {e}", file.display()))?;
    for k in ["server", "export", "mount"] {
        if c.get(k).is_some_and(|v| !v.is_string()) {
            return Err(format!("{}: \"{k}\" must be a string", file.display()));
        }
    }
    Ok(c)
}

/// The module `index.html` loads: its first `<script type="module" src>`.
fn client_entry(dir: &Path, html: &str) -> Result<PathBuf, String> {
    let a = Regex::new(r#"(?is)<script\b[^>]*\btype\s*=\s*["']module["'][^>]*\bsrc\s*=\s*["']([^"']+)["']"#)
        .expect("a valid pattern");
    let b = Regex::new(r#"(?is)<script\b[^>]*\bsrc\s*=\s*["']([^"']+)["'][^>]*\btype\s*=\s*["']module["']"#)
        .expect("a valid pattern");
    let Some(m) = a.captures(html).or_else(|| b.captures(html)) else {
        return Err("index.html loads no module script (<script type=\"module\" src=\"/src/main.tsx\">): lyite reads the client entry from it".into());
    };
    let src = &m[1];
    let file = dir.join(src.strip_prefix('/').unwrap_or(src));
    if !file.exists() {
        return Err(format!("index.html loads {src}, which does not exist"));
    }
    Ok(file)
}

fn find(dir: &Path, base: &str) -> Option<PathBuf> {
    EXTENSIONS
        .iter()
        .map(|e| dir.join(format!("{base}{e}")))
        .find(|p| p.exists())
}

/// Each way an app commonly names a server entry, in the places an app keeps it.
fn app_server_entry(dir: &Path) -> Option<PathBuf> {
    let re = Regex::new(r"export\s+(async\s+)?(function|const)\s+render\b|export\s*\{[^}]*\brender\b")
        .expect("a valid pattern");
    for place in [dir.join("src"), dir.to_path_buf()] {
        for name in SERVER_ENTRIES {
            if let Some(f) = find(&place, name) {
                if std::fs::read_to_string(&f).is_ok_and(|t| re.is_match(&t)) {
                    return Some(f);
                }
            }
        }
    }
    None
}

fn package_version(dir: &Path, name: &str) -> Option<String> {
    let text = std::fs::read_to_string(dir.join("node_modules").join(name).join("package.json")).ok()?;
    let v: Value = serde_json::from_str(&text).ok()?;
    v.get("version")?.as_str().map(str::to_string)
}

fn package_major(dir: &Path, name: &str) -> Option<u64> {
    package_version(dir, name)?.split('.').next()?.parse().ok()
}

/// Whether a `react-router-dom` before 7, whose server router lives in `react-router-dom/server`.
fn old_router_dom(dir: &Path) -> bool {
    package_major(dir, "react-router-dom").is_some_and(|v| v < 7)
}

/// Whether anything under `n` calls `createRoot` or `hydrateRoot`.
struct Mounts(bool);
impl<'a> Visit<'a> for Mounts {
    fn visit_call_expression(&mut self, it: &CallExpression<'a>) {
        let name = match &it.callee {
            Expression::Identifier(i) => i.name.as_str(),
            Expression::StaticMemberExpression(m) => m.property.name.as_str(),
            _ => "",
        };
        if name == "createRoot" || name == "hydrateRoot" {
            self.0 = true;
        }
        if !self.0 {
            walk::walk_call_expression(self, it);
        }
    }
}

/// The one argument of the first `<something>.render(<tree>)` under a node.
struct RenderArg(Option<Span>);
impl<'a> Visit<'a> for RenderArg {
    fn visit_call_expression(&mut self, it: &CallExpression<'a>) {
        if self.0.is_none() {
            if let Expression::StaticMemberExpression(m) = &it.callee {
                if m.property.name == "render" && it.arguments.len() == 1 {
                    if let Some(e) = it.arguments[0].as_expression() {
                        self.0 = Some(e.span());
                        return;
                    }
                }
            }
        }
        if self.0.is_none() {
            walk::walk_call_expression(self, it);
        }
    }
}

fn render_arg(s: &Statement<'_>) -> Option<Span> {
    let mut v = RenderArg(None);
    v.visit_statement(s);
    v.0
}

struct Edit {
    start: u32,
    end: u32,
    text: &'static str,
}

/// The browser router's tag names under a tree.
struct Routers(Vec<Edit>);
impl<'a> Visit<'a> for Routers {
    fn visit_jsx_opening_element(&mut self, it: &JSXOpeningElement<'a>) {
        if let JSXElementName::IdentifierReference(i) = &it.name {
            if i.name == "BrowserRouter" {
                self.0.push(Edit {
                    start: i.span.start,
                    end: i.span.end,
                    text: "StaticRouter location={url}",
                });
            }
        }
        walk::walk_jsx_opening_element(self, it);
    }
    fn visit_jsx_closing_element(&mut self, it: &JSXClosingElement<'a>) {
        if let JSXElementName::IdentifierReference(i) = &it.name {
            if i.name == "BrowserRouter" {
                self.0.push(Edit {
                    start: i.span.start,
                    end: i.span.end,
                    text: "StaticRouter",
                });
            }
        }
        walk::walk_jsx_closing_element(self, it);
    }
}

fn splice(text: &str, base: u32, mut edits: Vec<Edit>) -> String {
    edits.sort_by_key(|e| e.start);
    let mut out = String::new();
    let mut at = 0usize;
    for e in edits {
        out.push_str(&text[at..(e.start - base) as usize]);
        out.push_str(e.text);
        at = (e.end - base) as usize;
    }
    out.push_str(&text[at..]);
    out
}

/// The server entry written from the client entry: its own statements, less the ones that mount into the page, and
/// `renderPage(url)` returning the tree the client renders. The browser router in that tree becomes the server
/// router at the request's URL. Imports that were relative are made absolute, since the file lives under `.lyite/`.
pub fn generate_entry(dir: &Path, client_file: &Path) -> Result<String, String> {
    let mut store = Store::new(dir);
    let file = store
        .load(client_file)
        .ok_or_else(|| format!("{}: cannot be read", client_file.display()))?;
    let text = file.text;
    let rel = |at: u32| {
        format!(
            "{}:{}",
            crate::translator::store::relative(dir, client_file),
            file.line_of(at)
        )
    };
    let name = crate::translator::store::relative(dir, client_file);
    let top = &file.parsed.program.body;

    let render_at = top
        .iter()
        .position(|s| matches!(s, Statement::ExpressionStatement(_)) && render_arg(s).is_some());
    let Some(render_at) = render_at else {
        let nested = top
            .iter()
            .any(|s| !matches!(s, Statement::ImportDeclaration(_)) && render_arg(s).is_some());
        return Err(if nested {
            format!("{name} renders inside a function, so lyite cannot tell what to render on the server. Add a server entry that exports render(url) (set \"server\" in lyite.json, or name it src/entry-server.tsx).")
        } else {
            format!("{name} has no root.render(<App />) call: lyite renders on the server what the client entry renders. Add a server entry that exports render(url) (set \"server\" in lyite.json, or name it src/entry-server.tsx).")
        });
    };
    let arg = render_arg(&top[render_at]).expect("found above");
    let body = &text[arg.start as usize..arg.end as usize];

    let mut import_edits: Vec<String> = Vec::new();
    let mut keep: Vec<String> = Vec::new();
    let mut router = false;
    let spec_re = Regex::new(r#"(from\s*|import\s*)(["'])[^"']+["']"#).expect("a valid pattern");
    for (i, s) in top.iter().enumerate() {
        if i == render_at {
            continue;
        }
        let span = s.span();
        let stmt_text = &text[span.start as usize..span.end as usize];
        if let Statement::ImportDeclaration(imp) = s {
            let spec = imp.source.value.as_str();
            if spec == "react-dom/client" || spec == "react-dom" {
                continue;
            }
            let mut line = stmt_text.to_string();
            if spec.starts_with('.') {
                let abs = crate::translator::config::resolve(client_file.parent().unwrap_or(dir), spec);
                // Only the specifier changes; `$` in a path must stay literal.
                let abs = slash(&abs);
                line = spec_re
                    .replace(&line, |c: &regex::Captures| {
                        format!("{}{}{}{}", &c[1], &c[2], abs, &c[2])
                    })
                    .to_string();
            }
            let specs: &[ImportDeclarationSpecifier] = imp.specifiers.as_ref().map_or(&[], |v| v.as_slice());
            let has_namespace = specs
                .iter()
                .any(|x| matches!(x, ImportDeclarationSpecifier::ImportNamespaceSpecifier(_)));
            let named: Vec<&ImportSpecifier> = specs
                .iter()
                .filter_map(|x| match x {
                    ImportDeclarationSpecifier::ImportSpecifier(n) => Some(&**n),
                    _ => None,
                })
                .collect();
            let is_browser = |e: &&ImportSpecifier| {
                e.local.name == "BrowserRouter"
                    && crate::translator::store::module_export_name(&e.imported) == "BrowserRouter"
            };
            if (spec == "react-router" || spec == "react-router-dom") && !has_namespace && named.iter().any(is_browser)
            {
                router = true;
                let to = if spec == "react-router-dom" && old_router_dom(dir) {
                    "react-router-dom/server"
                } else {
                    spec
                };
                let rest: Vec<&str> = named
                    .iter()
                    .filter(|e| e.local.name != "BrowserRouter")
                    .map(|e| &text[e.span.start as usize..e.span.end as usize])
                    .collect();
                import_edits.push(format!("import {{ StaticRouter }} from '{to}';"));
                if !rest.is_empty() {
                    import_edits.push(format!("import {{ {} }} from '{spec}';", rest.join(", ")));
                }
                continue;
            }
            keep.push(line);
            continue;
        }
        // The statements that mount into the page do not run on a server; everything else the entry sets up does.
        let mut m = Mounts(false);
        m.visit_statement(s);
        if m.0 {
            continue;
        }
        keep.push(stmt_text.to_string());
    }

    // The tree: the browser router becomes the server router, at the request's URL.
    let mut routers = Routers(Vec::new());
    if let Statement::ExpressionStatement(es) = &top[render_at] {
        find_arg_and_visit(&es.expression, arg, &mut routers);
    }
    if !router
        && Regex::new(r"\bBrowserRouter\b")
            .expect("a valid pattern")
            .is_match(body)
    {
        return Err(format!(
            "{}: BrowserRouter is not imported from react-router or react-router-dom, so lyite cannot swap it for the server router",
            rel(arg.start)
        ));
    }
    let tree = splice(body, arg.start, routers.0);
    if Regex::new(r"\b(createHashRouter|HashRouter)\b")
        .expect("a valid pattern")
        .is_match(text)
    {
        return Err(format!(
            "{}: a hash router keeps the page in the part of the URL a server never receives, so there is nothing to render for a request. Add a server entry that exports render(url) (see docs/react-apps.md).",
            rel(top[render_at].span().start)
        ));
    }
    let shim_file = dir.join(OUT).join("router.ts");
    let shim = shim_file.exists();
    let mut lines: Vec<String> = Vec::new();
    lines.extend(import_edits);
    lines.push("import { renderToString } from 'react-dom/server';".into());
    if shim {
        lines.push(format!("import {{ prepare, state }} from '{}';", slash(&shim_file)));
    }
    lines.extend(keep);
    lines.push(String::new());
    lines.push("export async function renderPage(url: string, origin: string) {".into());
    if shim {
        lines.push(format!("  await prepare(url, origin, () => renderToString({tree}));"));
        lines.push("  if (state.redirect) return { redirect: state.redirect, status: state.status };".into());
    }
    lines.push(format!("  const html = renderToString({tree});"));
    lines.push(format!(
        "  return {{ html, status: {} }};",
        if shim { "state.status" } else { "200" }
    ));
    lines.push("}".into());
    lines.push(String::new());
    Ok(lines.join("\n"))
}

/// Visits the argument expression whose span is `arg` within a call tree.
fn find_arg_and_visit<'a>(e: &Expression<'a>, arg: Span, v: &mut Routers) {
    struct Find<'v, 'r> {
        arg: Span,
        v: &'v mut Routers,
        _p: std::marker::PhantomData<&'r ()>,
    }
    impl<'a, 'v, 'r> Visit<'a> for Find<'v, 'r> {
        fn visit_expression(&mut self, it: &Expression<'a>) {
            if it.span() == self.arg {
                self.v.visit_expression(it);
            } else {
                walk::walk_expression(self, it);
            }
        }
    }
    let mut f = Find {
        arg,
        v,
        _p: std::marker::PhantomData,
    };
    f.visit_expression(e);
}

/// Writes `<app>/.lyite/` for the app and says what it found.
pub fn prepare(app_dir: &Path) -> Result<Prepared, String> {
    let dir = std::path::absolute(app_dir)
        .map_err(|e| format!("{}: {e}", app_dir.display()))?;
    let index = dir.join("index.html");
    if !index.exists() {
        return Err(format!(
            "{}: no index.html: lyite serves an app whose index.html loads its client entry",
            dir.display()
        ));
    }
    let config = read_config(&dir)?;
    let html = std::fs::read_to_string(&index).map_err(|e| e.to_string())?;
    let client = client_entry(&dir, &html)?;
    let lyite = dir.join(OUT);
    let io = |e: std::io::Error| format!("{}: {e}", lyite.display());
    std::fs::create_dir_all(&lyite).map_err(io)?;
    std::fs::write(lyite.join(".gitignore"), "*\n").map_err(io)?;

    let mount = match config.get("mount").and_then(Value::as_str) {
        Some(m) => m.to_string(),
        None => {
            let text = std::fs::read_to_string(&client).unwrap_or_default();
            Regex::new(r#"getElementById\(\s*['"]([^'"]+)['"]"#)
                .expect("a valid pattern")
                .captures(&text)
                .map_or("root".to_string(), |c| c[1].to_string())
        }
    };
    let id_re = Regex::new(&format!(r#"\bid\s*=\s*["']{}["']"#, regex::escape(&mount))).expect("a valid pattern");
    if !id_re.is_match(&html) {
        return Err(format!("index.html has no element with id=\"{mount}\" for the app to render into (set \"mount\" in lyite.json if it mounts elsewhere)"));
    }

    // The router the server build gives the app in place of its own, when the app has one.
    let router = if dir.join("node_modules/react-router").exists() {
        Some("react-router")
    } else if dir.join("node_modules/react-router-dom").exists() {
        Some("react-router-dom")
    } else {
        None
    };
    let mut aliases: Vec<&str> = Vec::new();
    match router {
        Some(router) => {
            let dom = package_major(&dir, "react-router-dom");
            let main = if dom.is_some_and(|v| v < 7) {
                "react-router-dom"
            } else {
                router
            };
            let server_pkg = if main == "react-router-dom" {
                "react-router-dom/server"
            } else {
                "react-router"
            };
            std::fs::write(lyite.join("router.ts"), router_shim(main, server_pkg)).map_err(io)?;
            aliases.push(main);
            if main == "react-router-dom" && dir.join("node_modules/react-router").exists() {
                aliases.push("react-router");
            }
        }
        None => {
            let _ = std::fs::remove_file(lyite.join("router.ts"));
        }
    }
    let entry_name = config
        .get("export")
        .and_then(Value::as_str)
        .unwrap_or("render")
        .to_string();
    let (server_file, source) = if let Some(server) = config.get("server").and_then(Value::as_str) {
        let f = crate::translator::config::resolve(&dir, server);
        if !f.exists() {
            return Err(format!("lyite.json: \"server\" names {server}, which does not exist"));
        }
        (f, "app")
    } else if let Some(own) = app_server_entry(&dir) {
        (own, "app")
    } else {
        let f = lyite.join("entry.tsx");
        std::fs::write(&f, generate_entry(&dir, &client)?).map_err(io)?;
        (f, "generated")
    };

    for (name, text) in VITE_FILES {
        std::fs::write(lyite.join(name), text).map_err(io)?;
    }
    let ssr = json!({"entry": slash(server_file.strip_prefix(&dir).unwrap_or(&server_file)), "router": aliases});
    std::fs::write(lyite.join("ssr.json"), ssr.to_string()).map_err(io)?;
    let tsconfig = json!({"compilerOptions": {"allowJs": true, "checkJs": false, "target": "ESNext", "module": "ESNext",
        "moduleResolution": "Bundler", "skipLibCheck": true, "noEmit": true, "jsx": "react-jsx"}, "include": ["server/*.js"]});
    std::fs::write(lyite.join("tsconfig.json"), tsconfig.to_string()).map_err(io)?;
    let generated = source == "generated";
    let entry = if generated {
        "renderPage".to_string()
    } else {
        entry_name
    };
    let build = json!({"tsconfig": "tsconfig.json", "entries": [{"file": "server/entry.js", "export": entry}], "out": "program.json"});
    std::fs::write(
        lyite.join("build.json"),
        serde_json::to_string_pretty(&build).map_err(|e| e.to_string())?,
    )
    .map_err(io)?;

    let app = AppFile {
        mount,
        entry,
        source,
        result: if generated { "page" } else { "html" },
        react: package_version(&dir, "react"),
    };
    let mut j =
        json!({"mount": app.mount, "entry": app.entry, "source": app.source, "hydrate": true, "result": app.result});
    if let Some(r) = &app.react {
        j["react"] = json!(r);
    }
    std::fs::write(lyite.join("app.json"), j.to_string()).map_err(io)?;
    Ok(Prepared { app })
}
