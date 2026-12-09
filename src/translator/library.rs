//! Libraries: the JavaScript a package ships, read as one program of its own, followed from an import to the
//! declaration that makes what is imported.

use oxc_ast::ast::*;
use oxc_ast_visit::{walk, Visit};
use oxc_span::Span;
use serde_json::{json, Map, Value};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use super::ctx::{scope_of, LibFacts, Translator};
use super::modules::{data, REACT_MODULES};
use super::resolve::{exports_subpath, exports_target, is_declaration, read_package, resolve_module, split_specifier};
use super::store::{Binding, DeclKind, ExportEntry, File, ImportKind, ItemKind};
use super::walks::nested_vars;

fn is_js(p: &Path) -> bool {
    p.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| matches!(e, "js" | "mjs" | "cjs" | "jsx"))
}

fn is_code(p: &Path) -> bool {
    p.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| matches!(e, "js" | "mjs" | "cjs" | "jsx" | "ts" | "mts" | "cts" | "tsx"))
}

/// The file an `exports` or `imports` entry names: the ES module build first (`module`, as bundlers read it), as an
/// `import` entry is often a wrapper that re-exports a CommonJS file. A list is tried in order.
fn pick_condition(e: &Value) -> Option<String> {
    match e {
        Value::String(s) => Some(s.clone()),
        Value::Array(a) => a.iter().find_map(pick_condition),
        Value::Object(o) => ["module", "import", "default", "require", "node"]
            .iter()
            .find_map(|k| o.get(*k).and_then(pick_condition)),
        _ => None,
    }
}

/// A file of code at `p`, as a bundler finds one: the path itself, then with an extension, then its index file.
fn code_file(p: &Path) -> Option<PathBuf> {
    let is_file = |f: &Path| !is_declaration(f) && std::fs::metadata(f).is_ok_and(|m| m.is_file());
    let mut candidates: Vec<PathBuf> = vec![p.to_path_buf()];
    for x in [".js", ".mjs", ".cjs", ".jsx", ".json"] {
        let mut s = p.as_os_str().to_os_string();
        s.push(x);
        candidates.push(PathBuf::from(s));
    }
    for x in ["index.js", "index.mjs", "index.cjs"] {
        candidates.push(p.join(x));
    }
    candidates.into_iter().find(|f| is_file(f))
}

/// The JavaScript a type declaration describes, beside it; the declaration itself when there is none.
fn js_beside(file: &Path) -> PathBuf {
    let name = file.file_name().and_then(|n| n.to_str()).unwrap_or("");
    let (stem, exts): (&str, &[&str]) = if let Some(s) = name.strip_suffix(".d.ts") {
        (s, &["js", "mjs", "jsx", "cjs"])
    } else if let Some(s) = name.strip_suffix(".d.mts") {
        (s, &["mjs"])
    } else if let Some(s) = name.strip_suffix(".d.cts") {
        (s, &["cjs"])
    } else {
        return file.to_path_buf();
    };
    for e in exts {
        let c = file.with_file_name(format!("{stem}.{e}"));
        if c.exists() {
            return c;
        }
    }
    file.to_path_buf()
}

fn word_in(text: &str) -> bool {
    static RE: OnceLock<regex::Regex> = OnceLock::new();
    RE.get_or_init(|| regex::Regex::new(r"\b(module|exports|require)\b").expect("a valid pattern"))
        .is_match(text)
}

impl Translator {
    // ---- finding a library's file -------------------------------------------------------------------------

    /// The file a library import resolves to, without reading it: always JavaScript a package ships, never its
    /// type declarations, found as Node and bundlers find it.
    pub fn library_entry_file(&mut self, spec: &str, from: &Path) -> Option<PathBuf> {
        let dir_of = |p: &Path| p.parent().unwrap_or(Path::new("/")).to_path_buf();
        if spec.starts_with('.') || Path::new(spec).is_absolute() {
            let base = super::config::resolve(&dir_of(from), spec);
            if let Some(f) = code_file(&base) {
                return Some(f);
            }
            let mut opts = self.options_for(from).clone();
            opts.module_resolution = Some("bundler".into());
            return resolve_module(spec, from, &opts, true, false).map(|r| js_beside(&r.path));
        }
        // `#name`: the package's own subpath imports, read with the conditions of `exports`.
        if spec.starts_with('#') {
            let mut dir = dir_of(from);
            while dir.parent().is_some() && !dir.join("package.json").exists() {
                dir = dir.parent()?.to_path_buf();
            }
            let pkg = read_package(&dir)?;
            let own = pkg.get("imports")?.as_object()?.clone();
            let target: Option<String> = if let Some(v) = own.get(spec) {
                pick_condition(v)
            } else {
                let mut matches: Vec<&String> = own
                    .keys()
                    .filter(|k| {
                        k.find('*')
                            .is_some_and(|i| spec.starts_with(&k[..i]) && spec.ends_with(&k[i + 1..]))
                    })
                    .collect();
                matches.sort_by_key(|k| std::cmp::Reverse(k.len()));
                matches.first().and_then(|k| {
                    let i = k.find('*')?;
                    let star = &spec[i..spec.len() - (k.len() - i - 1)];
                    pick_condition(&own[*k]).map(|t| t.replace('*', star))
                })
            };
            let target = target?;
            return if target.starts_with('.') {
                let p = super::config::resolve(&dir, &target);
                code_file(&p).or_else(|| p.exists().then(|| js_beside(&p)))
            } else {
                self.library_entry_file(&target, &dir.join("package.json"))
            };
        }
        let (name, sub) = split_specifier(spec);
        let dir = self
            .package_dir(&name, from)
            .or_else(|| self.types_free_package_dir(spec, from))?;
        let pkg = read_package(&dir)?;
        // A subpath of a package without `exports` that has a package.json of its own: its ES module build.
        if pkg.get("exports").is_none() && sub != "." {
            let stub = dir.join(&sub).join("package.json");
            if stub.exists() {
                let st = read_package(&dir.join(&sub))?;
                let file = st.get("module").or_else(|| st.get("main")).and_then(Value::as_str);
                if let Some(file) = file {
                    return code_file(&super::config::resolve(stub.parent()?, file));
                }
            }
        }
        let exp: Option<String> = match pkg.get("exports") {
            Some(exports) => {
                let conditions_only = !exports.is_object() || !exports.as_object()?.keys().any(|k| k.starts_with('.'));
                if conditions_only {
                    if sub == "." {
                        pick_condition(exports)
                    } else {
                        None
                    }
                } else {
                    let obj = exports.as_object()?;
                    if let Some(v) = obj.get(&sub) {
                        pick_condition(v)
                    } else {
                        let mut matches: Vec<&String> = obj
                            .keys()
                            .filter(|k| {
                                k.find('*')
                                    .is_some_and(|i| sub.starts_with(&k[..i]) && sub.ends_with(&k[i + 1..]))
                            })
                            .collect();
                        matches.sort_by_key(|k| std::cmp::Reverse(k.len()));
                        matches.first().and_then(|k| {
                            let i = k.find('*')?;
                            let star = &sub[i..sub.len() - (k.len() - i - 1)];
                            pick_condition(&obj[*k]).map(|t| t.replace('*', star))
                        })
                    }
                }
            }
            None => {
                if sub == "." {
                    Some(
                        pkg.get("module")
                            .and_then(Value::as_str)
                            .or_else(|| pkg.get("main").and_then(Value::as_str))
                            .unwrap_or("index.js")
                            .to_string(),
                    )
                } else {
                    Some(sub.clone())
                }
            }
        };
        let exp = exp?;
        // A package whose built files are not there (an unbuilt workspace package) has no code to read.
        let at = super::config::resolve(&dir, &exp);
        code_file(&at).or_else(|| at.exists().then(|| js_beside(&at)))
    }

    /// The package's directory in the nearest `node_modules` above `from` that has it.
    fn package_dir(&self, name: &str, from: &Path) -> Option<PathBuf> {
        let mut d = from.parent()?.to_path_buf();
        loop {
            let candidate = d.join("node_modules").join(name);
            if candidate.join("package.json").exists() {
                return Some(candidate);
            }
            d = d.parent()?.to_path_buf();
        }
    }

    /// Where TypeScript resolves a package that no `node_modules` above the importer holds (a path alias): the
    /// directory of the nearest package.json above the file it resolves to, unless that is a package of types only.
    fn types_free_package_dir(&mut self, spec: &str, from: &Path) -> Option<PathBuf> {
        let mut opts = self.options_for(from).clone();
        opts.module_resolution = Some("bundler".into());
        let r = resolve_module(spec, from, &opts, true, false)?;
        if r.path.to_string_lossy().contains("/node_modules/@types/") {
            return None;
        }
        let mut dir = r.path.parent()?.to_path_buf();
        while dir.parent().is_some() && !dir.join("package.json").exists() {
            dir = dir.parent()?.to_path_buf();
        }
        dir.join("package.json").exists().then_some(dir)
    }

    fn library_entry(&mut self, spec: &str, from: &Path) -> Option<&'static File> {
        let f = self.library_entry_file(spec, from)?;
        Some(self.library_file(&f))
    }

    // ---- reading library files ----------------------------------------------------------------------------

    fn add_known(&mut self, file: &'static File) {
        if self.library_known.contains_key(&file.path) {
            return;
        }
        let acts = file
            .items
            .iter()
            .any(|i| matches!(i.kind, ItemKind::Other | ItemKind::Enum(_)));
        self.library_known.insert(
            file.path.clone(),
            LibFacts {
                file: file.id,
                module: file.parsed.module_syntax,
                imports: file.imports.iter().map(|i| i.spec.clone()).collect(),
                acts,
            },
        );
    }

    /// Library files read as one program. A file that is not a module is left to a program of its own.
    pub fn library_files(&mut self, files: Vec<PathBuf>) {
        let mut todo: Vec<PathBuf> = Vec::new();
        for f in files {
            if !todo.contains(&f) && !self.library_known.contains_key(&f) && is_js(&f) {
                todo.push(f);
            }
        }
        if todo.len() < 2 {
            return;
        }
        let mut loaded: Vec<&'static File> = Vec::new();
        for f in &todo {
            if let Some(file) = self.store.load(f) {
                loaded.push(file);
            }
        }
        let modules: Vec<&'static File> = loaded.into_iter().filter(|f| f.parsed.module_syntax).collect();
        if modules.len() < 2 {
            return;
        }
        for m in modules {
            self.add_known(m);
        }
    }

    pub fn library_file(&mut self, file: &Path) -> &'static File {
        let f = self.store.load(file).unwrap_or(self.cur);
        self.add_known(f);
        f
    }

    pub fn is_common_js(&self, f: &File) -> bool {
        if f.is_declaration {
            return false;
        }
        let name = f.path.file_name().and_then(|n| n.to_str()).unwrap_or("");
        if !(name.ends_with(".js") || name.ends_with(".cjs") || name.ends_with(".jsx")) {
            return false;
        }
        if f.items.iter().any(|i| {
            matches!(
                i.kind,
                ItemKind::Import | ItemKind::ExportList | ItemKind::ExportAssign(_)
            ) || matches!(
                i.stmt,
                oxc_ast::ast::Statement::ExportDeclaration(_) | oxc_ast::ast::Statement::ExportDefaultDeclaration(_)
            )
        }) {
            return false;
        }
        name.ends_with(".cjs") || word_in(f.text)
    }

    // ---- one export of a library file ---------------------------------------------------------------------

    /// One export of a library file, followed through `export { x } from`, `import x; export { x }` and
    /// `export * from` to the declaration that makes it.
    pub fn library_export(&mut self, spec: &str, from: &Path, name: &str, at: Span, depth: u32) -> Value {
        // React and the host's modules are what they are everywhere, however a library reaches them.
        if REACT_MODULES.contains(&spec) {
            return json!({"k": "react", "n": name});
        }
        if self.is_node_builtin(spec) {
            return json!({"k": "host", "n": format!("{spec}#{name}")});
        }
        if self.linked(spec) {
            let ns = self
                .link
                .as_ref()
                .and_then(|l| l.exposed.get(spec))
                .cloned()
                .unwrap_or_default();
            let found = self
                .link
                .as_ref()
                .and_then(|l| l.modules.get(&ns))
                .and_then(|m| m.get(name))
                .cloned();
            return match found {
                Some(v) => v,
                None => self.problem(at, &format!("{spec} as the prelude exposes it has no export {name}")),
            };
        }
        let Some(lib) = self.library_entry(spec, from) else {
            return self.problem(at, &format!("library {spec} has no runtime export {name}"));
        };
        if depth > 32 {
            return self.problem(at, &format!("library {spec} has no runtime export {name}"));
        }
        if lib.is_declaration {
            let rel = lib.rel.clone();
            return self.problem(
                at,
                &format!("only a type declaration is available ({rel}); the library must ship its source"),
            );
        }
        // A CommonJS module, as Node imports one: its `module.exports` is the default export, and a name is read from it.
        if self.is_common_js(lib) {
            let ex = self.cjs_exports(lib);
            return if name == "default" {
                ex
            } else {
                json!({"k": "get", "o": ex, "p": {"k": "lit", "v": name}})
            };
        }
        let lib_path = lib.path.clone();
        let entry = if lib.parsed.module_syntax {
            lib.exports.own.get(name).cloned()
        } else {
            None
        };
        if let Some(entry) = entry {
            match entry {
                ExportEntry::From { spec: s, name: n } => {
                    return self.library_export(&s, &lib_path, &n, at, depth + 1);
                }
                ExportEntry::Spec(local) => {
                    match lib.scope.get(&local).cloned() {
                        Some(Binding::Import(b)) => {
                            return match b.kind {
                                ImportKind::Namespace => self.library_module(&b.spec, &lib_path, at),
                                ImportKind::Named(n) => self.library_export(&b.spec, &lib_path, &n, at, depth + 1),
                                ImportKind::Default => {
                                    self.library_export(&b.spec, &lib_path, "default", at, depth + 1)
                                }
                            };
                        }
                        Some(Binding::Decls(list)) => {
                            if let Some(d) = list.first() {
                                return self.decl_ref(*d, at);
                            }
                        }
                        None => {}
                    }
                    return self.problem(at, "unsupported reference to ExportSpecifier");
                }
                ExportEntry::NamespaceFrom { spec: s } => return self.library_module(&s, &lib_path, at),
                ExportEntry::Own(n) => {
                    if let Some(Binding::Decls(list)) = lib.scope.get(&n) {
                        let d = list
                            .iter()
                            .find(|d| !matches!(d.kind, DeclKind::Other(_)))
                            .or(list.first());
                        if let Some(d) = d {
                            return self.decl_ref(*d, at);
                        }
                    }
                }
                ExportEntry::Decl(d) => return self.decl_ref(d, at),
                ExportEntry::DefaultName { decl, .. } => return self.decl_ref(decl, at),
            }
        }
        // `export * from './x.js'`: the first module that has the name.
        if name != "default" {
            for s in lib.exports.stars.clone() {
                let before = self.out.problems.len();
                let r = self.library_export(&s, &lib_path, name, at, depth + 1);
                if self.out.problems.len() == before {
                    return r;
                }
                self.out.problems.truncate(before);
            }
        }
        self.problem(at, &format!("library {spec} has no runtime export {name}"))
    }

    // ---- a library module as a whole ----------------------------------------------------------------------

    /// What `import * as m from 'lib'` or `require('lib')` gives: an ES module's namespace, each export followed to
    /// the code that makes it, or a CommonJS module's `module.exports`; React and the host's modules as everywhere.
    pub fn library_module(&mut self, spec: &str, from: &Path, at: Span) -> Value {
        if REACT_MODULES.contains(&spec) {
            return json!({"k": "react", "n": "*"});
        }
        if self.is_node_builtin(spec) {
            return json!({"k": "host", "n": spec});
        }
        if self.linked(spec) {
            let ns = self
                .link
                .as_ref()
                .and_then(|l| l.exposed.get(spec))
                .cloned()
                .unwrap_or_default();
            return json!({"k": "ns", "id": ns});
        }
        let Some(file) = self.library_entry_file(spec, from) else {
            let rel = self.rel(from);
            return self.problem(at, &format!("library {spec} cannot be found from {rel}"));
        };
        if file.extension().is_some_and(|e| e == "json") {
            return std::fs::read_to_string(&file).map_or(json!({"k": "undef"}), |t| data(&t));
        }
        // A stylesheet or other asset: nothing to read on the server.
        if !is_code(&file) {
            return json!({"k": "obj", "props": []});
        }
        let sf = self.library_file(&file);
        if sf.is_declaration {
            let rel = self.rel(&file);
            return self.problem(
                at,
                &format!("only a type declaration is available ({rel}); the library must ship its source"),
            );
        }
        if self.is_common_js(sf) {
            self.cjs_exports(sf)
        } else {
            self.library_namespace(sf, at)
        }
    }

    /// An ES module of a library as a namespace: every name it exports, its own and those it re-exports.
    pub fn library_namespace(&mut self, sf: &'static File, at: Span) -> Value {
        let id = sf.rel.clone();
        if self.out.modules.contains_key(&id) {
            return json!({"k": "ns", "id": id});
        }
        self.out.modules.insert(id.clone(), json!({}));
        // The modules it re-exports from are read together: a package of a thousand icons is one program.
        let mut targets: Vec<PathBuf> = Vec::new();
        for imp in sf.imports.iter().filter(|i| i.used && is_reexport(sf, &i.spec)) {
            if let Some(t) = self.library_entry_file(&imp.spec, &sf.path) {
                targets.push(t);
            }
        }
        self.library_files(targets);
        let mut seen: Vec<PathBuf> = Vec::new();
        let names = self.library_export_names(sf, &mut seen);
        let path = sf.path.clone();
        let mut exports = Map::new();
        let spec = path.to_string_lossy().to_string();
        for name in names {
            let v = self.library_export(&spec, &path, &name, at, 0);
            exports.insert(name, v);
        }
        self.out.modules.insert(id.clone(), Value::Object(exports));
        json!({"k": "ns", "id": id})
    }

    fn library_export_names(&mut self, sf: &'static File, seen: &mut Vec<PathBuf>) -> Vec<String> {
        if seen.contains(&sf.path) {
            return Vec::new();
        }
        seen.push(sf.path.clone());
        let mut names: Vec<String> = Vec::new();
        let add = |names: &mut Vec<String>, n: String| {
            if !names.contains(&n) {
                names.push(n);
            }
        };
        for st in sf.parsed.program.body.iter() {
            match st {
                Statement::TSExportAssignment(_) => add(&mut names, "default".into()),
                Statement::ExportNamedDeclaration(e) if !e.export_kind.is_type() => {
                    for s in e.specifiers.iter().filter(|s| !s.export_kind.is_type()) {
                        add(&mut names, super::store::module_export_name(&s.exported));
                    }
                }
                Statement::ExportFromDeclaration(e) if !e.export_kind.is_type() => {
                    for s in e.specifiers.iter().filter(|s| !s.export_kind.is_type()) {
                        add(&mut names, super::store::module_export_name(&s.exported));
                    }
                }
                Statement::ExportAllDeclaration(e) if !e.export_kind.is_type() => match &e.exported {
                    Some(n) => add(&mut names, super::store::module_export_name(n)),
                    None => {
                        let spec = e.source.value.to_string();
                        if let Some(target) = self.library_entry_file(&spec, &sf.path) {
                            if is_js(&target) {
                                let tf = self.library_file(&target);
                                for n in self.library_export_names(tf, seen) {
                                    if n != "default" {
                                        add(&mut names, n);
                                    }
                                }
                            }
                        }
                    }
                },
                Statement::ExportDefaultDeclaration(_) => add(&mut names, "default".into()),
                Statement::ExportDeclaration(e) => match &e.declaration {
                    Declaration::FunctionDeclaration(f) => {
                        if let Some(i) = &f.id {
                            add(&mut names, i.name.to_string());
                        }
                    }
                    Declaration::ClassDeclaration(c) => {
                        if let Some(i) = &c.id {
                            add(&mut names, i.name.to_string());
                        }
                    }
                    Declaration::VariableDeclaration(v) => {
                        for d in v.declarations.iter() {
                            for n in super::walks::names_of(&d.id) {
                                add(&mut names, n);
                            }
                        }
                    }
                    _ => {}
                },
                _ => {}
            }
        }
        names
    }

    // ---- CommonJS modules ---------------------------------------------------------------------------------

    /// A library file with no `import` or `export` that uses `module`, `exports` or `require` is CommonJS: its code
    /// runs once, the first time something reads it, as the body of a function given `exports`, `require` and
    /// `module`, and what it leaves in `module.exports` is its value.
    pub fn cjs_exports(&mut self, sf: &'static File) -> Value {
        let id = format!("{}#module.exports", sf.rel);
        if self.out.globals.contains_key(&id) {
            return json!({"k": "ref", "id": id});
        }
        self.out.globals.insert(id.clone(), json!({}));
        self.translated.insert(sf.id);
        let saved = self.cur;
        self.cur = sf;
        let sc = scope_of(&["exports", "require", "module", "arguments"]);
        let stmts: &'static [super::store::Stmt] = &sf.parsed.program.body;
        let vars: Vec<String> = {
            let moved = &mut self.moved_vars;
            let mut mark = |p: usize| {
                moved.insert(p);
            };
            nested_vars(stmts, &mut mark)
        };
        let vars: Vec<String> = vars.into_iter().filter(|n| !sc.borrow().contains(n)).collect();
        for n in &vars {
            sc.borrow_mut().insert(n.clone());
        }
        let mut body: Vec<Value> = vars
            .iter()
            .map(|n| json!({"k": "let", "pat": {"k": "id", "n": n}, "v": {"k": "undef"}}))
            .collect();
        for d in sf.parsed.program.directives.iter() {
            let v = self.string_lit(&d.expression.value, d.expression.lone_surrogates, d.expression.span);
            body.push(json!({"k": "expr", "v": v}));
        }
        let ls = vec![sc.clone()];
        body.extend(self.block(stmts, &ls, Some(&sc)));
        let cjs_params: Vec<Value> = ["exports", "require", "module"]
            .iter()
            .map(|n| json!({"pat": {"k": "id", "n": n}}))
            .collect();
        let code = json!({"params": cjs_params, "body": body});
        let module = json!({"k": "var", "n": "module"});
        let exports_of = json!({"k": "get", "o": module, "p": {"k": "lit", "v": "exports"}});
        let req = self.require_for(sf);
        let init = json!({"k": "call", "f": {"k": "fn", "fn": {"params": [{"pat": {"k": "id", "n": "module"}}], "arrow": true, "body": [
            {"k": "expr", "v": {"k": "call", "f": {"k": "get", "o": {"k": "fn", "fn": code}, "p": {"k": "lit", "v": "call"}}, "a": [exports_of, exports_of, req, module]}},
            {"k": "ret", "v": exports_of}
        ]}}, "a": [{"k": "obj", "props": [{"k": "prop", "key": {"k": "lit", "v": "exports"}, "v": {"k": "obj", "props": []}}]}]});
        self.out.globals.insert(id.clone(), json!({"init": init}));
        self.cur = saved;
        json!({"k": "ref", "id": id})
    }

    /// The `require` a module is given: each module it names with a literal is known here and read when the call
    /// is made; any other name throws, as Node's does for a module that is not there.
    pub fn require_for(&mut self, sf: &'static File) -> Value {
        struct V {
            specs: Vec<(String, Span)>,
        }
        impl<'a> Visit<'a> for V {
            fn visit_call_expression(&mut self, it: &CallExpression<'a>) {
                if let (Expression::Identifier(f), 1) = (&it.callee, it.arguments.len()) {
                    if f.name.to_ascii_lowercase().ends_with("require") {
                        let s: Option<String> = match &it.arguments[0] {
                            Argument::StringLiteral(s) => Some(s.value.to_string()),
                            Argument::TemplateLiteral(t) if t.expressions.is_empty() => {
                                t.quasis[0].value.cooked.as_ref().map(|c| c.to_string())
                            }
                            _ => None,
                        };
                        if let Some(s) = s {
                            if !self.specs.iter().any(|(x, _)| *x == s) {
                                self.specs.push((s, it.span));
                            }
                        }
                    }
                }
                walk::walk_call_expression(self, it);
            }
        }
        let mut v = V { specs: Vec::new() };
        v.visit_program(sf.parsed.program);
        let id = json!({"k": "var", "n": "id"});
        let missing = json!({"k": "throw", "v": {"k": "new", "f": {"k": "global", "n": "Error"}, "a": [
            {"k": "bin", "op": "+", "a": {"k": "bin", "op": "+", "a": {"k": "lit", "v": "Cannot find module '"}, "b": id}, "b": {"k": "lit", "v": "'"}}
        ]}});
        let saved = self.cur;
        self.cur = sf;
        let mut cases: Vec<Value> = Vec::new();
        for (spec, at) in v.specs {
            let m = self.library_module(&spec, &sf.path, at);
            cases.push(json!({"test": {"k": "lit", "v": spec}, "body": [{"k": "ret", "v": m}]}));
        }
        cases.push(json!({"test": Value::Null, "body": [missing]}));
        self.cur = saved;
        json!({"k": "fn", "fn": {"params": [{"pat": {"k": "id", "n": "id"}}], "body": [{"k": "switch", "v": id, "cases": cases}]}})
    }

    /// Every library file the program reached has its top-level statements run when imported, like the app's own,
    /// dependencies first. Returns the files in that order, as ids.
    pub fn visit_lib(&mut self, file: &Path, seen: &mut std::collections::HashSet<PathBuf>, order: &mut Vec<String>) {
        if !seen.insert(file.to_path_buf()) {
            return;
        }
        let (module, imports, acts) = match self.library_known.get(file) {
            Some(f) => (f.module, f.imports.clone(), f.acts),
            None => return,
        };
        // Only ES modules: a CommonJS file's top level runs when something requires it.
        if !module {
            return;
        }
        for spec in imports {
            if self.is_node_builtin(&spec) || REACT_MODULES.contains(&spec.as_str()) || self.linked(&spec) {
                continue;
            }
            if let Some(target) = self.library_entry_file(&spec, file) {
                if self.library_known.contains_key(&target) {
                    self.visit_lib(&target, seen, order);
                }
            }
        }
        if acts {
            self.effects_of(file);
        }
        order.push(self.rel(file));
    }
}

/// Whether a specifier is one the file re-exports from (`export … from`).
fn is_reexport(sf: &File, spec: &str) -> bool {
    sf.parsed.program.body.iter().any(|st| match st {
        Statement::ExportAllDeclaration(e) => e.source.value == spec,
        Statement::ExportFromDeclaration(e) => e.source.value == spec,
        _ => false,
    })
}

#[allow(dead_code)]
fn unused() {
    let _ = exports_subpath;
    let _ = exports_target;
}
