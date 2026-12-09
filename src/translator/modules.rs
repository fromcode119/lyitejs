//! What a name refers to, and a module as a whole: its namespace, what evaluating it runs, and the order a program
//! evaluates its modules in.

use oxc_ast::ast::*;
use oxc_span::{GetSpan, Span};
use serde_json::{json, Value};
use std::collections::HashSet;
use std::path::{Path, PathBuf};

use super::ctx::{has, scope, undef, Packed, Scopes, Translator};
use super::resolve::{is_declaration, resolve_module};
use super::store::{Binding, Decl, DeclKind, Ex, ExportEntry, File, ImportBinding, ImportKind, Item, ItemKind};
use super::walks::hands_over;

pub const REACT_MODULES: [&str; 5] = [
    "react",
    "react/jsx-runtime",
    "react-dom",
    "react-dom/server",
    "react-dom/client",
];

const NODE_BUILTINS: [&str; 31] = [
    "fs",
    "path",
    "url",
    "module",
    "crypto",
    "os",
    "util",
    "stream",
    "events",
    "http",
    "https",
    "zlib",
    "child_process",
    "worker_threads",
    "buffer",
    "assert",
    "net",
    "tls",
    "vm",
    "perf_hooks",
    "async_hooks",
    "process",
    "readline",
    "querystring",
    "string_decoder",
    "timers",
    "dns",
    "",
    "",
    "",
    "",
];

/// Browser objects are absent on the server; `process` carries the environment the host gives the render.
const HOST: [&str; 49] = [
    "window",
    "document",
    "navigator",
    "location",
    "localStorage",
    "sessionStorage",
    "history",
    "process",
    "self",
    "requestAnimationFrame",
    "cancelAnimationFrame",
    "setTimeout",
    "clearTimeout",
    "setInterval",
    "clearInterval",
    "queueMicrotask",
    "fetch",
    "performance",
    "crypto",
    "matchMedia",
    "getComputedStyle",
    "HTMLElement",
    "Element",
    "Node",
    "Event",
    "CustomEvent",
    "IntersectionObserver",
    "ResizeObserver",
    "MutationObserver",
    "structuredClone",
    "atob",
    "btoa",
    "TextEncoder",
    "TextDecoder",
    "Buffer",
    "require",
    "module",
    "exports",
    "__dirname",
    "__filename",
    "",
    "",
    "",
    "",
    "",
    "",
    "",
    "",
    "",
];

const GLOBALS: [&str; 41] = [
    "Proxy",
    "Array",
    "Function",
    "Object",
    "String",
    "Number",
    "Boolean",
    "Math",
    "JSON",
    "Date",
    "RegExp",
    "Map",
    "Set",
    "Symbol",
    "Error",
    "TypeError",
    "RangeError",
    "ReferenceError",
    "SyntaxError",
    "EvalError",
    "URIError",
    "AggregateError",
    "Promise",
    "Iterator",
    "Reflect",
    "Intl",
    "URL",
    "URLSearchParams",
    "encodeURIComponent",
    "decodeURIComponent",
    "encodeURI",
    "decodeURI",
    "parseInt",
    "parseFloat",
    "isNaN",
    "isFinite",
    "undefined",
    "NaN",
    "Infinity",
    "globalThis",
    "console",
];
const GLOBALS_MORE: [&str; 3] = ["WeakMap", "WeakSet", "BigInt"];

/// What a symbol stands for once its aliases are followed.
#[derive(Clone, Copy)]
pub enum Sym {
    Decl(Decl),
    Module(&'static File),
    Unknown,
}

impl Translator {
    pub fn linked(&self, spec: &str) -> bool {
        self.link.as_ref().is_some_and(|l| l.exposed.contains_key(spec))
    }

    pub fn is_node_builtin(&self, m: &str) -> bool {
        m.starts_with("node:") || {
            let first = m.split('/').next().unwrap_or("");
            !first.is_empty() && NODE_BUILTINS.contains(&first)
        }
    }

    pub fn is_global_name(name: &str) -> bool {
        GLOBALS.contains(&name) || GLOBALS_MORE.contains(&name)
    }

    pub fn is_host_name(name: &str) -> bool {
        !name.is_empty() && HOST.contains(&name)
    }

    // ---- the program --------------------------------------------------------------------------------------

    /// Whether an import resolves, for the program TypeScript would build, to a file it reads.
    pub fn alias_module(&mut self, spec: &str, from: &Path) -> Option<&'static File> {
        // A library's files are read as programs of their own, with no path aliases.
        if self.linked(spec) || !self.program.contains(from) {
            return None;
        }
        let opts = self.options_for(from).clone();
        let r = resolve_module(spec, from, &opts, true, true)?;
        if r.external {
            return None;
        }
        if !self.program.contains(&r.path) {
            return None;
        }
        self.store.load(&r.path)
    }

    /// The program's files: the roots, and what they import as resolved, never what a library ships.
    pub fn build_program(&mut self, roots: Vec<PathBuf>) {
        let mut work: Vec<PathBuf> = Vec::new();
        for r in roots {
            if self.program.insert(r.clone()) {
                work.push(r);
            }
        }
        while let Some(path) = work.pop() {
            let Some(file) = self.store.load(&path) else { continue };
            if !file.lang.is_code() {
                continue;
            }
            let specs: Vec<String> = file
                .imports
                .iter()
                .map(|i| i.spec.clone())
                .chain(file.dynamic.iter().cloned())
                .collect();
            for spec in specs {
                if self.linked(&spec) {
                    continue;
                }
                let opts = self.options_for(&path).clone();
                let Some(r) = resolve_module(&spec, &path, &opts, true, true) else {
                    continue;
                };
                if r.external {
                    continue;
                }
                if self.program.insert(r.path.clone()) {
                    work.push(r.path);
                }
            }
        }
    }

    pub fn in_program(&self, p: &Path) -> bool {
        self.program.contains(p)
    }

    /// `moduleFile`: where an import is from, as a file, including assets and aliased paths.
    pub fn module_file(&mut self, spec: &str, from: &Path) -> Option<PathBuf> {
        let opts = self.options_for(from).clone();
        if let Some(r) = resolve_module(spec, from, &opts, true, true) {
            if !is_declaration(&r.path) {
                return Some(r.path);
            }
        }
        if spec.starts_with('.') {
            let f = super::config::resolve(from.parent().unwrap_or(Path::new("/")), spec);
            return f.exists().then_some(f);
        }
        let base = opts
            .base_url
            .clone()
            .or_else(|| opts.paths_base.clone())
            .unwrap_or_else(|| from.parent().unwrap_or(Path::new("/")).to_path_buf());
        for (pat, targets) in &opts.paths {
            let rest: Option<String> = match pat.find('*') {
                None => (spec == pat).then(String::new),
                Some(star) => {
                    let (pre, post) = (&pat[..star], &pat[star + 1..]);
                    (spec.starts_with(pre) && spec.ends_with(post) && spec.len() >= pre.len() + post.len())
                        .then(|| spec[star..spec.len() - post.len()].to_string())
                }
            };
            let Some(rest) = rest else { continue };
            for t in targets {
                let f = super::config::resolve(&base, &t.replacen('*', &rest, 1));
                if f.is_file() {
                    return Some(f);
                }
            }
        }
        None
    }

    // ---- symbols ------------------------------------------------------------------------------------------

    /// The symbol a top-level name of a file stands for.
    pub fn local_sym(&mut self, file: &'static File, name: &str, depth: u32) -> Sym {
        if depth > 32 {
            return Sym::Unknown;
        }
        match file.scope.get(name) {
            None => Sym::Unknown,
            Some(Binding::Import(b)) => {
                let b = b.clone();
                self.import_sym(file, &b, depth + 1)
            }
            Some(Binding::Decls(list)) => {
                let value = list.iter().find(|d| !matches!(d.kind, DeclKind::Other(_)));
                Sym::Decl(*value.or(list.first()).expect("a binding has a declaration"))
            }
        }
    }

    pub fn import_sym(&mut self, file: &'static File, b: &ImportBinding, depth: u32) -> Sym {
        let Some(m) = self.alias_module(&b.spec, &file.path) else {
            return Sym::Unknown;
        };
        match &b.kind {
            ImportKind::Namespace => Sym::Module(m),
            ImportKind::Named(n) => self.export_sym(m, n, depth + 1).unwrap_or(Sym::Unknown),
            ImportKind::Default => self.export_sym(m, "default", depth + 1).unwrap_or(Sym::Unknown),
        }
    }

    /// What a module exports under a name, followed through its re-exports; `None` when it exports nothing by it.
    pub fn export_sym(&mut self, file: &'static File, name: &str, depth: u32) -> Option<Sym> {
        if depth > 32 {
            return Some(Sym::Unknown);
        }
        // A JSON module's default export is its value.
        if name == "default" && file.lang == super::source::Language::Json {
            return Some(Sym::Module(file));
        }
        if let Some(entry) = file.exports.own.get(name) {
            return Some(match entry {
                ExportEntry::Own(n) | ExportEntry::Spec(n) => self.local_sym(file, n, depth + 1),
                ExportEntry::Decl(d) => Sym::Decl(*d),
                ExportEntry::DefaultName { name, .. } => self.local_sym(file, name, depth + 1),
                ExportEntry::From { spec, name } => match self.alias_module(spec, &file.path) {
                    Some(m) => self.export_sym(m, name, depth + 1).unwrap_or(Sym::Unknown),
                    None => Sym::Unknown,
                },
                ExportEntry::NamespaceFrom { spec } => match self.alias_module(spec, &file.path) {
                    Some(m) => Sym::Module(m),
                    None => Sym::Unknown,
                },
            });
        }
        if name == "default" {
            return None;
        }
        for spec in file.exports.stars.iter() {
            if let Some(m) = self.alias_module(spec, &file.path) {
                if let Some(s) = self.export_sym(m, name, depth + 1) {
                    return Some(s);
                }
            }
        }
        None
    }

    /// Every name a module exports: its own, then those of the modules it re-exports from.
    pub fn export_names(&mut self, file: &'static File, depth: u32, out: &mut Vec<String>) {
        if depth > 32 {
            return;
        }
        for k in file.exports.own.keys() {
            if !out.contains(k) {
                out.push(k.clone());
            }
        }
        for spec in file.exports.stars.iter() {
            if let Some(m) = self.alias_module(spec, &file.path) {
                let mut inner = Vec::new();
                self.export_names(m, depth + 1, &mut inner);
                for k in inner {
                    if k != "default" && !out.contains(&k) {
                        out.push(k);
                    }
                }
            }
        }
    }

    // ---- identifiers --------------------------------------------------------------------------------------

    /// What an identifier refers to: a local of the function being translated, a module-level declaration, React,
    /// or a JavaScript global.
    pub fn resolve_ident(&mut self, name: &str, span: Span, l: &Scopes, typeof_arg: bool) -> Value {
        let probing = std::mem::take(&mut self.probe) || typeof_arg;
        let used = self.used.take().unwrap_or(span);
        if has(l, name) {
            return json!({"k": "var", "n": name});
        }
        let file = self.cur;
        match file.scope.get(name).cloned() {
            None => self.global_or_missing(name, typeof_arg, probing, used),
            Some(Binding::Import(b)) => self.import_ref(name, &b, span, file),
            Some(Binding::Decls(_)) => match self.local_sym(file, name, 0) {
                Sym::Decl(d) => self.decl_ref(d, span),
                Sym::Module(m) => {
                    let p = m.path.clone();
                    self.ns_of(&p, span)
                }
                Sym::Unknown => self.global_or_missing(name, typeof_arg, probing, used),
            },
        }
    }

    /// A name no declaration of the program makes: the standard library's, the host's, or nobody's.
    fn global_or_missing(&mut self, name: &str, typeof_arg: bool, probing: bool, used: Span) -> Value {
        // A global of the standard library the runtime does not have: named here, at translation, unless the code
        // only asks whether it is there.
        if !probing && super::builtins::registry().global_missing(name) {
            return self.problem(used, &format!("{name} is not implemented in lyite"));
        }
        let libs = self.lib_names();
        // In a JavaScript file TypeScript gives `require` a symbol of its own, with no declaration behind it.
        let js_require = name == "require" && matches!(self.cur.lang, super::source::Language::JavaScript);
        if libs.language.contains(name) || libs.host.contains(name) {
            if Self::is_global_name(name) {
                return json!({"k": "global", "n": name});
            }
            if Self::is_host_name(name) || libs.host.contains(name) {
                return json!({"k": "host", "n": name});
            }
            return json!({"k": "global", "n": name});
        }
        if Self::is_host_name(name) && libs.node.contains(name) {
            return json!({"k": "host", "n": name});
        }
        if Self::is_global_name(name) {
            return json!({"k": "global", "n": name});
        }
        if Self::is_host_name(name) && !js_require {
            return json!({"k": "host", "n": name});
        }
        // A name declared nowhere: `typeof` of it is "undefined", and reading it throws, as in JavaScript.
        if typeof_arg && !js_require {
            return json!({"k": "host", "n": name});
        }
        not_defined(name)
    }

    /// The path of a built-in an expression names (`Intl.NumberFormat`): a global the program does not declare, or
    /// a local that holds one.
    pub fn global_path(&mut self, e: &'static Ex, l: &Scopes) -> Option<String> {
        match e {
            Expression::TSAsExpression(x) => self.global_path(&x.expression, l),
            Expression::TSSatisfiesExpression(x) => self.global_path(&x.expression, l),
            Expression::TSNonNullExpression(x) => self.global_path(&x.expression, l),
            Expression::TSTypeAssertion(x) => self.global_path(&x.expression, l),
            Expression::ParenthesizedExpression(x) => self.global_path(&x.expression, l),
            Expression::Identifier(i) => {
                let name = i.name.as_str();
                if has(l, name) {
                    return self.aliases.get(name).cloned();
                }
                if self.cur.scope.contains_key(name) {
                    return None;
                }
                super::builtins::registry().knows(name).then(|| name.to_string())
            }
            Expression::StaticMemberExpression(m) => {
                let base = self.global_path(&m.object, l)?;
                Some(format!("{base}.{}", m.property.name))
            }
            _ => None,
        }
    }

    /// The member of a built-in that `object.name` reads when the runtime does not have it, named by its path.
    pub fn missing_member(&mut self, object: &'static Ex, name: &str, l: &Scopes) -> Option<String> {
        let owner = self.global_path(object, l)?;
        let reg = super::builtins::registry();
        if !reg.member_missing(&owner, name) || format!("{owner}.{name}") == "String.raw" {
            return None;
        }
        // A method of an instance of a built-in that is itself missing: the constructor is what is named.
        if let Some(ctor) = owner.strip_suffix(".prototype") {
            if reg.path_missing(ctor) {
                return None;
            }
        }
        Some(format!("{owner}.{name}"))
    }

    fn import_ref(&mut self, name: &str, b: &ImportBinding, span: Span, file: &'static File) -> Value {
        let m = b.spec.as_str();
        let imported = match &b.kind {
            ImportKind::Named(n) => n.as_str(),
            ImportKind::Namespace => "*",
            ImportKind::Default => "default",
        };
        // A module the prelude exposes: its value there.
        if self.linked(m) {
            let ns = self
                .link
                .as_ref()
                .and_then(|l| l.exposed.get(m))
                .cloned()
                .unwrap_or_default();
            if matches!(b.kind, ImportKind::Namespace) {
                return json!({"k": "ns", "id": ns});
            }
            let found = self
                .link
                .as_ref()
                .and_then(|l| l.modules.get(&ns))
                .and_then(|x| x.get(imported))
                .cloned();
            return match found {
                Some(v) => v,
                None => {
                    let what = format!("{m} as the prelude exposes it has no export {imported}");
                    self.problem(span, &what)
                }
            };
        }
        if REACT_MODULES.contains(&m) {
            return json!({"k": "react", "n": imported});
        }
        if matches!(b.kind, ImportKind::Namespace) {
            let from = file.path.clone();
            return match self.module_file(m, &from) {
                Some(f) => self.ns_of(&f, span),
                None => self.library_module(m, &from, span),
            };
        }
        let real = self.import_sym(file, b, 0);
        let imp_name = match &b.kind {
            ImportKind::Named(n) => n.as_str(),
            _ => "default",
        };
        // `createRequire(import.meta.url)`, as a server bundle's banner makes `require`: the modules this file names.
        if (m == "module" || m == "node:module") && imp_name == "createRequire" {
            let req = self.require_for(file);
            return json!({"k": "fn", "fn": {"params": [], "body": [{"k": "ret", "v": req}], "arrow": true}});
        }
        if self.is_node_builtin(m) {
            return json!({"k": "host", "n": format!("{m}#{imp_name}")});
        }
        // A stylesheet imported for its text (`import css from './x.css'`, Vite's `?raw`).
        if imp_name == "default" && (m.ends_with(".css") || m.ends_with(".css?raw")) {
            let spec = m.strip_suffix("?raw").unwrap_or(m);
            if let Some(f) = self.module_file(spec, &file.path) {
                if let Ok(text) = std::fs::read_to_string(&f) {
                    return json!({"k": "lit", "v": text});
                }
            }
        }
        if m == "@emotion/hash" && imp_name == "default" {
            return json!({"k": "global", "n": "@emotion/hash"});
        }
        let library = match real {
            Sym::Decl(d) => self.store.get(d.file).is_declaration || self.is_common_js(self.store.get(d.file)),
            Sym::Module(_) => false,
            Sym::Unknown => true,
        };
        if library {
            let from = file.path.clone();
            return self.library_export(m, &from, imp_name, span, 0);
        }
        match real {
            Sym::Decl(d) => self.decl_ref(d, span),
            Sym::Module(f) if f.lang == super::source::Language::Json => data(f.text),
            Sym::Module(f) => {
                let p = f.path.clone();
                self.ns_of(&p, span)
            }
            Sym::Unknown => {
                if Self::is_global_name(name) {
                    json!({"k": "global", "n": name})
                } else {
                    not_defined(name)
                }
            }
        }
    }

    /// A reference to a declaration: its global, or the problem that says why it has none.
    pub fn decl_ref(&mut self, decl: Decl, span: Span) -> Value {
        let mut decl = decl;
        let file = self.store.get(decl.file);
        // An overloaded function: its signatures come first, the one with a body is the code.
        if let DeclKind::Function(f) = decl.kind {
            if f.body.is_none() && !file.is_declaration {
                if let Some(id) = &f.id {
                    if let Some(Binding::Decls(list)) = file.scope.get(id.name.as_str()) {
                        if let Some(d) = list
                            .iter()
                            .find(|d| matches!(d.kind, DeclKind::Function(g) if g.body.is_some()))
                        {
                            decl = *d;
                        }
                    }
                }
            }
        }
        // A declaration with no code behind it is never run as if it were the code.
        if decl.ambient {
            let rel = file.rel.clone();
            return self.problem(
                span,
                &format!("only a type declaration is available ({rel}); the library must ship its source"),
            );
        }
        match decl.kind {
            DeclKind::Function(_)
            | DeclKind::Class(_)
            | DeclKind::Var(..)
            | DeclKind::Enum(_)
            | DeclKind::ExportAssign(_)
            | DeclKind::Binding { .. } => json!({"k": "ref", "id": self.id_of(decl)}),
            DeclKind::Other(kind) => self.problem(span, &format!("unsupported reference to {kind}")),
        }
    }

    // ---- modules ------------------------------------------------------------------------------------------

    /// A module's namespace: every export, each standing for the declaration it resolves to.
    pub fn ns_of(&mut self, file: &Path, at: Span) -> Value {
        let id = self.rel(file);
        if self.out.modules.contains_key(&id) {
            return json!({"k": "ns", "id": id});
        }
        self.out.modules.insert(id.clone(), Packed::new(&json!({})));
        if file.extension().is_some_and(|e| e == "json") {
            let v = std::fs::read_to_string(file).map_or(undef(), |t| data(&t));
            self.out.modules.insert(id.clone(), Packed::new(&json!({"default": v})));
            return json!({"k": "ns", "id": id});
        }
        // Stylesheets and other assets: imported for their effect on the page, with nothing to read on the server.
        let is_code = file
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| matches!(e, "js" | "mjs" | "cjs" | "jsx" | "ts" | "mts" | "cts" | "tsx"));
        if !is_code {
            return json!({"k": "ns", "id": id});
        }
        let Some(sf) = self.source_of(file) else {
            // A module of a library that only another file of the library imports: read as libraries are.
            if file.exists() && !is_declaration(file) {
                self.out.modules.shift_remove(&id);
                let lib = self.library_file(file);
                return if self.is_common_js(lib) {
                    self.cjs_exports(lib)
                } else {
                    self.library_namespace(lib, at)
                };
            }
            return self.problem(at, &format!("module {id} is not in the TypeScript program"));
        };
        self.translated.insert(sf.id);
        let mut names = Vec::new();
        if sf.parsed.module_syntax {
            self.export_names(sf, 0, &mut names);
        }
        let mut exports = serde_json::Map::new();
        for name in names {
            let sym = self.export_sym(sf, &name, 0).unwrap_or(Sym::Unknown);
            let v = match sym {
                Sym::Unknown => continue,
                Sym::Module(m) => {
                    let p = m.path.clone();
                    self.ns_of(&p, at)
                }
                Sym::Decl(d) => {
                    // Types have no value at run time.
                    if let DeclKind::Other(k) = d.kind {
                        if k == "InterfaceDeclaration" || k == "TypeAliasDeclaration" {
                            continue;
                        }
                    }
                    if self.store.get(d.file).is_declaration {
                        continue;
                    }
                    self.decl_ref(d, Span::new(d.start, d.start))
                }
            };
            exports.insert(name, v);
        }
        self.out
            .modules
            .insert(id.clone(), Packed::new(&Value::Object(exports)));
        json!({"k": "ns", "id": id})
    }

    /// The tree of a file the program or a library read.
    pub fn source_of(&mut self, file: &Path) -> Option<&'static File> {
        if self.program.contains(file) {
            return self.store.load(file);
        }
        if self.library_known.contains_key(file) {
            return Some(self.library_file(file));
        }
        None
    }

    /// Evaluating a module: its classes and variables are created, and its top-level statements run, in order.
    pub fn init_of(&mut self, file: &Path, at: Span) {
        let id = self.rel(file);
        let code = file
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| matches!(e, "js" | "mjs" | "cjs" | "jsx" | "ts" | "mts" | "cts" | "tsx"));
        if self.out.inits.contains_key(&id) || !code {
            return;
        }
        self.out.inits.insert(id.clone(), Packed::new(&json!([])));
        let Some(sf) = self.source_of(file) else { return };
        let saved = self.cur;
        self.cur = sf;
        let mut list: Vec<Value> = Vec::new();
        // The modules it imports statically are evaluated first, once each, as JavaScript does.
        for dep in self.static_imports_of(sf) {
            if !self.in_program(&dep) && !self.library_known.contains_key(&dep) {
                continue;
            }
            self.init_of(&dep, at);
            let ns = self.ns_of(&dep, at);
            list.push(json!({"k": "import", "a": [], "ns": ns}));
        }
        self.cur = sf;
        for item in sf.items.iter() {
            match &item.kind {
                ItemKind::Class(decl, c) if c.id.is_some() => {
                    list.push(json!({"k": "ref", "id": self.id_of(*decl)}));
                }
                ItemKind::Enum(decl) => list.push(json!({"k": "ref", "id": self.id_of(*decl)})),
                ItemKind::Var { declare: false, decls } => {
                    for d in decls {
                        list.push(json!({"k": "ref", "id": self.id_of(d.decl)}));
                        for n in &d.names {
                            list.push(json!({"k": "ref", "id": self.id_of(*n)}));
                        }
                    }
                }
                ItemKind::ExportAssign(decl) => list.push(json!({"k": "ref", "id": self.id_of(*decl)})),
                _ => {
                    if let Some(e) = self.effect(item) {
                        list.push(e);
                    }
                }
            }
        }
        self.out.inits.insert(id, Packed::new(&Value::Array(list)));
        self.cur = saved;
    }

    /// A top-level statement that does something when the module is evaluated, as an expression.
    fn effect(&mut self, item: &Item) -> Option<Value> {
        let none: Scopes = Vec::new();
        match &item.kind {
            ItemKind::Directive | ItemKind::Import | ItemKind::ExportList | ItemKind::ExportAssign(_) => None,
            ItemKind::Class(decl, c) => {
                if c.id.is_some() && self.registers_itself(c) {
                    Some(json!({"k": "ref", "id": self.id_of(*decl)}))
                } else {
                    None
                }
            }
            ItemKind::Function | ItemKind::Enum(_) | ItemKind::Var { .. } | ItemKind::TypeOnly => None,
            ItemKind::Other => {
                let st = item.stmt;
                match st {
                    Statement::ExpressionStatement(e) => Some(self.expr(&e.expression, &none)),
                    Statement::IfStatement(_)
                    | Statement::ForStatement(_)
                    | Statement::ForInStatement(_)
                    | Statement::ForOfStatement(_)
                    | Statement::WhileStatement(_)
                    | Statement::DoWhileStatement(_)
                    | Statement::BlockStatement(_)
                    | Statement::TryStatement(_)
                    | Statement::SwitchStatement(_)
                    | Statement::LabeledStatement(_)
                    | Statement::ThrowStatement(_) => {
                        let own = scope();
                        let ls = vec![own.clone()];
                        let body = self.stmt(st, &ls, &own);
                        Some(
                            json!({"k": "call", "f": {"k": "fn", "fn": {"params": [], "body": body, "arrow": true}}, "a": []}),
                        )
                    }
                    other => Some(self.problem(other.span(), "top-level statement")),
                }
            }
        }
    }

    /// A class that acts when its module runs: one with a static block, or one whose static field hands the class to
    /// a call, as a registration does.
    fn registers_itself(&self, c: &'static Class<'static>) -> bool {
        let name = c.id.as_ref().map(|i| i.name.as_str()).unwrap_or("");
        c.body.body.iter().any(|m| match m {
            ClassElement::StaticBlock(_) => true,
            ClassElement::PropertyDefinition(p) => p.r#static && p.value.as_ref().is_some_and(|v| hands_over(v, name)),
            _ => false,
        })
    }

    /// A statically imported module's effects, made once.
    pub fn effects_of(&mut self, file: &Path) {
        let id = self.rel(file);
        if self.out.effects.contains_key(&id) {
            return;
        }
        self.out.effects.insert(id.clone(), Packed::new(&json!([])));
        let Some(sf) = self.source_of(file) else { return };
        self.translated.insert(sf.id);
        let saved = self.cur;
        self.cur = sf;
        let mut list = Vec::new();
        for item in sf.items.iter() {
            if let Some(e) = self.effect(item) {
                list.push(e);
            }
        }
        self.out.effects.insert(id, Packed::new(&Value::Array(list)));
        self.cur = saved;
    }

    /// The modules a file imports, as its compiled JavaScript does: an import used only for types is dropped, as a
    /// bundler does, so that module is not evaluated for it.
    fn imports_of(&self, file: &File) -> Vec<String> {
        file.imports
            .iter()
            .filter(|i| !i.type_only && i.used)
            .map(|i| i.spec.clone())
            .collect()
    }

    /// The program's own code modules a file imports statically, in import order.
    pub fn static_imports_of(&mut self, file: &'static File) -> Vec<PathBuf> {
        let mut list = Vec::new();
        for spec in self.imports_of(file) {
            if self.is_node_builtin(&spec) || REACT_MODULES.contains(&spec.as_str()) || self.linked(&spec) {
                continue;
            }
            let Some(target) = self.module_file(&spec, &file.path) else {
                continue;
            };
            let s = target.to_string_lossy();
            if s.contains("/node_modules/") || is_declaration(&target) {
                continue;
            }
            let code = target
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| matches!(e, "js" | "mjs" | "cjs" | "jsx" | "ts" | "mts" | "cts" | "tsx"));
            if !code {
                continue;
            }
            list.push(target);
        }
        list
    }

    /// Every module an entry's file imports statically, dependencies first, the file itself last.
    pub fn boot_order(&mut self, entry: &Path) -> Vec<PathBuf> {
        let mut seen: HashSet<PathBuf> = HashSet::new();
        let mut order = Vec::new();
        self.visit_boot(entry, &mut seen, &mut order);
        order
    }

    fn visit_boot(&mut self, file: &Path, seen: &mut HashSet<PathBuf>, order: &mut Vec<PathBuf>) {
        if !seen.insert(file.to_path_buf()) {
            return;
        }
        let deps = match self.store.load(file) {
            Some(f) if f.lang.is_code() => self.static_imports_of(f),
            _ => Vec::new(),
        };
        for d in deps {
            self.visit_boot(&d, seen, order);
        }
        order.push(file.to_path_buf());
    }

    /// `import.meta.url` makes a module's neighbours readable: only the files it names are shipped.
    pub fn ship_files_beside(&mut self, file: &'static File) {
        if !self.shipped.insert(file.id) {
            return;
        }
        self.out.touch("files");
        if self.out.files.is_none() {
            self.out.files = Some(Default::default());
        }
        let dir = file.path.parent().unwrap_or(Path::new("/")).to_path_buf();
        let mut found: Vec<String> = Vec::new();
        collect_strings(file, &mut found);
        for text in found {
            let Some(rest) = text.strip_prefix("./") else { continue };
            let parts: Vec<&str> = rest.split('/').collect();
            let named = !parts.is_empty()
                && parts
                    .iter()
                    .all(|p| !p.is_empty() && !p.starts_with('.') && !p.contains('\\') && !p.contains(':'));
            if !named {
                continue;
            }
            let mut abs = dir.clone();
            for p in &parts {
                abs.push(p);
            }
            let Ok(meta) = std::fs::metadata(&abs) else { continue };
            if !meta.is_file() {
                continue;
            }
            let (Ok(real), Ok(real_dir)) = (std::fs::canonicalize(&abs), std::fs::canonicalize(&dir)) else {
                continue;
            };
            let Ok(rel) = real.strip_prefix(&real_dir) else {
                continue;
            };
            let _ = rel;
            let name = abs.to_string_lossy();
            let is_code = [".js", ".mjs", ".cjs", ".jsx", ".ts", ".mts", ".cts", ".tsx", ".map"]
                .iter()
                .any(|e| name.ends_with(e));
            if is_code || parts.contains(&"node_modules") {
                continue;
            }
            let key = self.rel(&abs);
            if let Some(f) = &mut self.out.files {
                f.insert(key, abs);
            }
        }
    }

    pub fn glob(&mut self, c: &'static CallExpression<'static>, _l: &Scopes) -> Value {
        self.problem(c.span, "import.meta.glob is not supported by this translator yet")
    }
}

/// Every string a file holds that is written in full: its literals and templates without values.
fn collect_strings(file: &'static File, out: &mut Vec<String>) {
    use oxc_ast_visit::{walk, Visit};
    struct V<'o>(&'o mut Vec<String>);
    impl<'a, 'o> Visit<'a> for V<'o> {
        fn visit_string_literal(&mut self, it: &StringLiteral<'a>) {
            self.0.push(it.value.to_string());
        }
        fn visit_template_literal(&mut self, it: &TemplateLiteral<'a>) {
            if it.expressions.is_empty() {
                if let Some(c) = &it.quasis[0].value.cooked {
                    self.0.push(c.to_string());
                }
            }
            walk::walk_template_literal(self, it);
        }
    }
    V(out).visit_program(file.parsed.program);
}

/// Reading a name declared nowhere, as JavaScript does: a ReferenceError a `try` can catch.
pub fn not_defined(name: &str) -> Value {
    json!({"k": "call", "f": {"k": "fn", "fn": {"params": [], "body": [
        {"k": "throw", "v": {"k": "new", "f": {"k": "global", "n": "ReferenceError"}, "a": [{"k": "lit", "v": format!("{name} is not defined")}]}}
    ], "arrow": true}}, "a": []})
}

/// A JSON module's value: its text, which the server parses only if a render reads it.
pub fn data(text: &str) -> Value {
    match serde_json::from_str::<Value>(text) {
        Ok(v @ (Value::Object(_) | Value::Array(_))) => {
            let j = super::json::to_string(&v);
            json!({"k": "lit", "j": j})
        }
        Ok(v) => json!({"k": "lit", "v": v}),
        Err(_) => undef(),
    }
}
