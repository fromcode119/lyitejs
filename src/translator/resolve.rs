//! Module resolution as TypeScript does it (`moduleResolution` bundler/node): the file an import names, found
//! relative to the importer, through `paths` and `baseUrl`, or in the `node_modules` directories above it. A
//! package's types win over its JavaScript, as they do for TypeScript, so a package that ships declarations
//! resolves to a `.d.ts`, which is never code.

use serde_json::Value;
use std::path::{Path, PathBuf};

use super::config::resolve;
use super::tsconfig::Options;

/// Where an import resolved to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Resolved {
    pub path: PathBuf,
    /// Found through a `node_modules` directory (or inside one).
    pub external: bool,
}

pub fn is_declaration(p: &Path) -> bool {
    let n = p.file_name().and_then(|n| n.to_str()).unwrap_or("");
    n.ends_with(".d.ts") || n.ends_with(".d.mts") || n.ends_with(".d.cts") || is_arbitrary_declaration(n)
}

/// `x.d.css.ts` style declaration files are not used by this program.
fn is_arbitrary_declaration(_n: &str) -> bool {
    false
}

fn file_at(p: &Path) -> Option<PathBuf> {
    std::fs::metadata(p)
        .ok()
        .filter(|m| m.is_file())
        .map(|_| p.to_path_buf())
}

/// What TypeScript tries for a file name: the extension mapped to its TypeScript forms first, then as written.
fn candidates(base: &str, js: bool, json: bool) -> Vec<String> {
    let mut out = Vec::new();
    let strip = |s: &str, e: &str| s.strip_suffix(e).map(str::to_string);
    if let Some(stem) = strip(base, ".js").or_else(|| strip(base, ".jsx")) {
        let jsx = base.ends_with(".jsx");
        out.push(format!("{stem}.ts"));
        out.push(format!("{stem}.tsx"));
        out.push(format!("{stem}.d.ts"));
        if js {
            out.push(if jsx {
                format!("{stem}.jsx")
            } else {
                format!("{stem}.js")
            });
        }
        return out;
    }
    if let Some(stem) = strip(base, ".mjs") {
        out.push(format!("{stem}.mts"));
        out.push(format!("{stem}.d.mts"));
        if js {
            out.push(base.to_string());
        }
        return out;
    }
    if let Some(stem) = strip(base, ".cjs") {
        out.push(format!("{stem}.cts"));
        out.push(format!("{stem}.d.cts"));
        if js {
            out.push(base.to_string());
        }
        return out;
    }
    if base.ends_with(".json") {
        if json {
            out.push(base.to_string());
        }
        return out;
    }
    if [".ts", ".tsx", ".mts", ".cts"].iter().any(|e| base.ends_with(e)) {
        out.push(base.to_string());
        return out;
    }
    for e in [".ts", ".tsx", ".d.ts"] {
        out.push(format!("{base}{e}"));
    }
    if js {
        for e in [".js", ".jsx"] {
            out.push(format!("{base}{e}"));
        }
    }
    out
}

struct Ctx {
    js: bool,
    json: bool,
}

impl Ctx {
    /// `candidate` as a file, then as a directory: its package.json, then its index.
    fn load(&self, candidate: &Path, only_types: bool) -> Option<PathBuf> {
        let text = candidate.to_string_lossy().to_string();
        for c in candidates(&text, self.js && !only_types, self.json && !only_types) {
            if only_types && !is_ts_extension(&c) {
                continue;
            }
            if let Some(f) = file_at(Path::new(&c)) {
                return Some(f);
            }
        }
        self.load_directory(candidate, only_types)
    }

    fn load_directory(&self, dir: &Path, only_types: bool) -> Option<PathBuf> {
        if !dir.is_dir() {
            return None;
        }
        if let Some(pkg) = read_package(dir) {
            for f in ["typings", "types", "main"] {
                if let Some(v) = pkg.get(f).and_then(Value::as_str) {
                    let target = resolve(dir, v);
                    let t = target.to_string_lossy().to_string();
                    for c in candidates(&t, self.js && !only_types, false) {
                        if only_types && !is_ts_extension(&c) {
                            continue;
                        }
                        if let Some(found) = file_at(Path::new(&c)) {
                            return Some(found);
                        }
                    }
                    if let Some(found) = self.load_index(&target, only_types) {
                        return Some(found);
                    }
                }
            }
        }
        self.load_index(dir, only_types)
    }

    fn load_index(&self, dir: &Path, only_types: bool) -> Option<PathBuf> {
        if !dir.is_dir() {
            return None;
        }
        let mut names = vec!["index.ts", "index.tsx", "index.d.ts"];
        if self.js && !only_types {
            names.extend(["index.js", "index.jsx"]);
        }
        names.into_iter().find_map(|n| file_at(&dir.join(n)))
    }

    /// A path-mapped or base-relative name, as a file or directory.
    fn load_mapped(&self, candidate: &Path) -> Option<PathBuf> {
        self.load(candidate, false)
    }
}

fn is_ts_extension(c: &str) -> bool {
    [".ts", ".tsx", ".mts", ".cts"].iter().any(|e| c.ends_with(e))
}

pub fn read_package(dir: &Path) -> Option<Value> {
    let text = std::fs::read_to_string(dir.join("package.json")).ok()?;
    serde_json::from_str(&text).ok()
}

/// The file an `exports` (or `imports`) entry names under the conditions of a bundler: `types` and `import`, then
/// `default`; a list is tried in order.
pub fn exports_target(entry: &Value, conditions: &[&str]) -> Option<String> {
    match entry {
        Value::String(s) => Some(s.clone()),
        Value::Array(a) => a.iter().find_map(|e| exports_target(e, conditions)),
        Value::Object(m) => {
            for (k, v) in m {
                if k == "default" || conditions.contains(&k.as_str()) {
                    if let Some(t) = exports_target(v, conditions) {
                        return Some(t);
                    }
                }
            }
            None
        }
        _ => None,
    }
}

/// The target of a subpath in an `exports` map, patterns (`./*`) included.
pub fn exports_subpath(exports: &Value, sub: &str, conditions: &[&str]) -> Option<String> {
    let conditions_only = match exports {
        Value::String(_) | Value::Array(_) => true,
        Value::Object(m) => !m.keys().any(|k| k.starts_with('.')),
        _ => true,
    };
    if conditions_only {
        return if sub == "." {
            exports_target(exports, conditions)
        } else {
            None
        };
    }
    let m = exports.as_object()?;
    if let Some(e) = m.get(sub) {
        return exports_target(e, conditions);
    }
    let mut best: Option<(&String, &Value)> = None;
    for (k, v) in m {
        if let Some(star) = k.find('*') {
            let (pre, post) = (&k[..star], &k[star + 1..]);
            if sub.starts_with(pre)
                && sub.ends_with(post)
                && sub.len() >= pre.len() + post.len()
                && best.is_none_or(|(b, _)| k.len() > b.len())
            {
                best = Some((k, v));
            }
        }
    }
    let (k, v) = best?;
    let star = k.find('*')?;
    let matched = &sub[star..sub.len() - (k.len() - star - 1)];
    exports_target(v, conditions).map(|t| t.replace('*', matched))
}

/// The package a bare specifier names and the subpath inside it.
pub fn split_specifier(spec: &str) -> (String, String) {
    let parts: Vec<&str> = spec.split('/').collect();
    let n = if spec.starts_with('@') { 2 } else { 1 };
    let name = parts.iter().take(n).copied().collect::<Vec<_>>().join("/");
    let sub = format!(".{}", parts.iter().skip(n).map(|p| format!("/{p}")).collect::<String>());
    (name, sub)
}

/// `ts.resolveModuleName(spec, from, options)`: what an import resolves to, or nothing. Declarations come back
/// as `.d.ts` paths, since that is what TypeScript resolves them to; the caller decides what to do with them.
pub fn resolve_module(
    spec: &str,
    from: &Path,
    options: &Options,
    allow_js: bool,
    resolve_json: bool,
) -> Option<Resolved> {
    let ctx = Ctx {
        js: allow_js,
        json: resolve_json,
    };
    let dir = from.parent().unwrap_or(Path::new("/"));
    let in_node_modules = |p: &Path| p.components().any(|c| c.as_os_str() == "node_modules");
    if spec.starts_with('.') || Path::new(spec).is_absolute() {
        let path = ctx.load(&resolve(dir, spec), false)?;
        let external = in_node_modules(&path);
        return Some(Resolved { path, external });
    }
    // `paths`: the longest pattern the name matches.
    if !options.paths.is_empty() {
        let base = options
            .base_url
            .clone()
            .or_else(|| options.paths_base.clone())
            .unwrap_or_else(|| dir.to_path_buf());
        let mut best: Option<(&(String, Vec<String>), String)> = None;
        for entry in &options.paths {
            let pat = &entry.0;
            let matched = match pat.find('*') {
                None => (pat == spec).then(String::new),
                Some(star) => {
                    let (pre, post) = (&pat[..star], &pat[star + 1..]);
                    (spec.starts_with(pre) && spec.ends_with(post) && spec.len() >= pre.len() + post.len())
                        .then(|| spec[star..spec.len() - post.len()].to_string())
                }
            };
            if let Some(m) = matched {
                let better = best
                    .as_ref()
                    .is_none_or(|(b, _)| pat.find('*').unwrap_or(pat.len()) > b.0.find('*').unwrap_or(b.0.len()));
                if better {
                    best = Some((entry, m));
                }
            }
        }
        if let Some((entry, star)) = best {
            for target in &entry.1 {
                let t = target.replace('*', &star);
                let candidate = resolve(&base, &t);
                if let Some(path) = ctx.load_mapped(&candidate) {
                    let external = in_node_modules(&path);
                    return Some(Resolved { path, external });
                }
            }
        }
    }
    if let Some(base) = &options.base_url {
        if let Some(path) = ctx.load_mapped(&base.join(spec)) {
            let external = in_node_modules(&path);
            return Some(Resolved { path, external });
        }
    }
    let (name, sub) = split_specifier(spec);
    let conditions = ["types", "import"];
    let mut d = Some(dir);
    // Types anywhere above beat JavaScript: the declarations pass goes over every directory first.
    while let Some(here) = d {
        let modules = here.join("node_modules");
        if modules.is_dir() {
            if let Some(path) = package_file(&modules.join(&name), &name, &sub, &ctx, &conditions, true) {
                return Some(Resolved { path, external: true });
            }
            if let Some(path) = package_file(
                &modules.join("@types").join(name.replace('@', "").replace('/', "__")),
                &name,
                &sub,
                &ctx,
                &conditions,
                true,
            ) {
                return Some(Resolved { path, external: true });
            }
        }
        d = here.parent();
    }
    if allow_js {
        let mut d = Some(dir);
        while let Some(here) = d {
            let modules = here.join("node_modules");
            if modules.is_dir() {
                if let Some(path) = package_file(&modules.join(&name), &name, &sub, &ctx, &conditions, false) {
                    return Some(Resolved { path, external: true });
                }
            }
            d = here.parent();
        }
    }
    None
}

fn package_file(
    pkg_dir: &Path,
    _name: &str,
    sub: &str,
    ctx: &Ctx,
    conditions: &[&str],
    only_types: bool,
) -> Option<PathBuf> {
    if !pkg_dir.is_dir() {
        return None;
    }
    let pkg = read_package(pkg_dir);
    if let Some(exports) = pkg.as_ref().and_then(|p| p.get("exports")) {
        let target = exports_subpath(exports, sub, conditions)?;
        let at = resolve(pkg_dir, &target);
        let text = at.to_string_lossy().to_string();
        for c in candidates(&text, ctx.js && !only_types, false) {
            if only_types && !is_ts_extension(&c) {
                continue;
            }
            if let Some(f) = file_at(Path::new(&c)) {
                return Some(f);
            }
        }
        return None;
    }
    if sub == "." {
        ctx.load_directory(pkg_dir, only_types)
    } else {
        ctx.load(&pkg_dir.join(&sub[2..]), only_types)
    }
}
