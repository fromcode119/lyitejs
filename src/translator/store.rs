//! The files of a translation: each read once, parsed, and indexed by what the rest of the translator asks of
//! it: the names its top level declares, what it imports, and what it exports.
//!
//! A file is leaked: its syntax tree is borrowed for the rest of the process by the declarations queued for
//! translation, which TypeScript's translator also holds until it is done.

use indexmap::IndexMap;
use oxc_allocator::Allocator;
use oxc_ast::ast::*;
use oxc_ast_visit::{walk, Visit};
use oxc_span::GetSpan;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use super::source::{is_declaration_file, parse, Language, Parsed};

pub type FileId = usize;
pub type Stmt = Statement<'static>;
pub type Ex = Expression<'static>;

/// What a declaration is, with its place in the tree.
#[derive(Clone, Copy)]
pub enum DeclKind {
    /// A function with a body, or one of its overload signatures.
    Function(&'static Function<'static>),
    Class(&'static Class<'static>),
    /// A module-level `var`, `let` or `const`; the declarator names a pattern or a name.
    Var(&'static VariableDeclarator<'static>, VariableDeclarationKind),
    /// A name inside a destructuring declaration: `a` in `const { a } = v`.
    Binding {
        root: &'static VariableDeclarator<'static>,
        name: &'static str,
    },
    Enum(&'static TSEnumDeclaration<'static>),
    /// `export default <expression>` and `export = <expression>`.
    ExportAssign(&'static Ex),
    /// Declarations that are types or namespaces, which have no value to read; named by their syntax kind.
    Other(&'static str),
}

#[derive(Clone, Copy)]
pub struct Decl {
    pub file: FileId,
    pub kind: DeclKind,
    /// Where TypeScript says the node starts, as a byte offset: its first token, including `export`, modifiers and
    /// decorators.
    pub start: u32,
    /// `declare`d, or without code.
    pub ambient: bool,
}

#[derive(Clone)]
pub enum ImportKind {
    Named(String),
    Default,
    Namespace,
}

#[derive(Clone)]
pub struct ImportBinding {
    pub spec: String,
    pub kind: ImportKind,
    pub type_only: bool,
}

#[derive(Clone)]
pub enum Binding {
    Import(ImportBinding),
    /// The declarations of one name, in source order.
    Decls(Vec<Decl>),
}

#[derive(Clone)]
pub enum ExportEntry {
    /// `export function f`, `export const a`: the name is a declaration of the file itself.
    Own(String),
    /// `export { a as b }`: an alias for the local name `a`.
    Spec(String),
    /// `export default <expression>`, `export =`, `export default function () {}`.
    Decl(Decl),
    /// `export default name`: an alias for a local name, with the statement that makes it.
    DefaultName { name: String, decl: Decl },
    /// `export { name as x } from 'spec'`.
    From { spec: String, name: String },
    /// `export * as x from 'spec'`.
    NamespaceFrom { spec: String },
}

#[derive(Default)]
pub struct Exports {
    pub own: IndexMap<String, ExportEntry>,
    /// `export * from 'spec'`, in order.
    pub stars: Vec<String>,
}

/// One statement of a file's top level, as the translator tells them apart.
#[derive(Clone)]
pub enum ItemKind {
    /// `import … from`, `import x = require()`.
    Import,
    /// `export { … }`, `export * from`: statements that name things and make none.
    ExportList,
    /// `export default <expression>` and `export =`.
    ExportAssign(Decl),
    Class(Decl, &'static Class<'static>),
    Function,
    Enum(Decl),
    Var {
        declare: bool,
        decls: Vec<VarItem>,
    },
    /// Interfaces, type aliases, namespaces and empty statements.
    TypeOnly,
    /// A string expression statement (a directive).
    Directive,
    /// Any other statement: an expression, `if`, a loop, a block, `try`, …
    Other,
}

#[derive(Clone)]
pub struct VarItem {
    pub decl: Decl,
    /// The names of a destructuring pattern, each with its own id.
    pub names: Vec<Decl>,
}

#[derive(Clone)]
pub struct Item {
    /// The statement, or for an `export` the statement it exports.
    pub stmt: &'static Stmt,
    pub kind: ItemKind,
    pub start: u32,
}

pub struct File {
    pub id: FileId,
    pub path: PathBuf,
    /// Relative to the root, with `/`.
    pub rel: String,
    pub text: &'static str,
    pub parsed: Parsed<'static>,
    pub lang: Language,
    pub is_declaration: bool,
    pub scope: HashMap<String, Binding>,
    pub exports: Exports,
    pub items: Vec<Item>,
    /// Every `import` and `export … from` specifier in order, with its kind.
    pub imports: Vec<ImportRef>,
    /// The specifiers `import('…')` and `require('…')` name.
    pub dynamic: Vec<String>,
    /// For each non-ASCII character: its byte offset and the bytes it has beyond its UTF-16 length, summed.
    wide: Vec<(u32, u32)>,
}

#[derive(Clone)]
pub struct ImportRef {
    pub spec: String,
    pub type_only: bool,
    /// Whether anything is imported by value: a side-effect import, or a binding something reads.
    pub used: bool,
}

pub struct Store {
    root: PathBuf,
    files: Vec<&'static File>,
    by_path: HashMap<PathBuf, FileId>,
}

pub fn module_export_name(m: &ModuleExportName<'_>) -> String {
    match m {
        ModuleExportName::IdentifierName(n) => n.name.to_string(),
        ModuleExportName::IdentifierReference(n) => n.name.to_string(),
        ModuleExportName::StringLiteral(s) => s.value.to_string(),
    }
}

impl File {
    /// A UTF-16 offset for a byte offset, the position TypeScript names a node by.
    pub fn pos16(&self, byte: u32) -> u32 {
        let i = self.wide.partition_point(|(at, _)| *at < byte);
        if i == 0 {
            byte
        } else {
            byte - self.wide[i - 1].1
        }
    }

    pub fn line_of(&self, byte: u32) -> u32 {
        self.parsed.lines.line(byte)
    }
}

impl Store {
    pub fn new(root: &Path) -> Store {
        Store {
            root: root.to_path_buf(),
            files: Vec::new(),
            by_path: HashMap::new(),
        }
    }

    pub fn get(&self, id: FileId) -> &'static File {
        self.files[id]
    }

    pub fn find(&self, path: &Path) -> Option<&'static File> {
        self.by_path.get(path).map(|i| self.files[*i])
    }

    pub fn all(&self) -> &[&'static File] {
        &self.files
    }

    /// The file at `path`, read and parsed on first use.
    pub fn load(&mut self, path: &Path) -> Option<&'static File> {
        if let Some(f) = self.find(path) {
            return Some(f);
        }
        let bytes = std::fs::read(path).ok()?;
        let text = String::from_utf8_lossy(&bytes);
        let text = text.strip_prefix('\u{feff}').unwrap_or(&text).to_string();
        let text: &'static str = Box::leak(text.into_boxed_str());
        let lang = Language::of(path);
        let allocator: &'static Allocator = Box::leak(Box::new(arena_for(path, text, lang)));
        let parsed = if lang.is_code() {
            parse(allocator, path, text)
        } else {
            parse(allocator, Path::new("empty.js"), "")
        };
        let id = self.files.len();
        let rel = relative(&self.root, path);
        let mut wide = Vec::new();
        if !text.is_ascii() {
            let mut total = 0u32;
            for (at, c) in text.char_indices() {
                if !c.is_ascii() {
                    total += (c.len_utf8() - c.len_utf16()) as u32;
                    wide.push((at as u32 + c.len_utf8() as u32, total));
                }
            }
        }
        let mut file = File {
            id,
            path: path.to_path_buf(),
            rel,
            text,
            parsed,
            lang,
            is_declaration: is_declaration_file(path),
            scope: HashMap::new(),
            exports: Exports::default(),
            items: Vec::new(),
            imports: Vec::new(),
            dynamic: Vec::new(),
            wide,
        };
        if lang.is_code() {
            index(&mut file);
        }
        let file: &'static File = Box::leak(Box::new(file));
        self.files.push(file);
        self.by_path.insert(path.to_path_buf(), id);
        Some(file)
    }
}

/// The arena a file's syntax tree is built in. A tree grows its arena in chunks, and the last chunk is left mostly
/// empty: for a large file that is a third of what it holds, kept for the whole translation. A file whose tree is
/// large is parsed once to learn its size, and again into an arena of exactly that.
fn arena_for(path: &Path, text: &'static str, lang: Language) -> Allocator {
    const WORTH_SIZING: usize = 64 * 1024;
    if !lang.is_code() || text.len() * 4 < WORTH_SIZING {
        return Allocator::default();
    }
    let used = {
        let scratch = Allocator::default();
        drop(parse(&scratch, path, text));
        scratch.used_bytes()
    };
    if used < WORTH_SIZING {
        return Allocator::default();
    }
    Allocator::with_capacity(used + used / 64 + 4096)
}

/// `path.relative(root, file)`, with `/`.
pub fn relative(root: &Path, file: &Path) -> String {
    let rc: Vec<_> = root.components().collect();
    let fc: Vec<_> = file.components().collect();
    let common = rc.iter().zip(fc.iter()).take_while(|(a, b)| a == b).count();
    let mut parts: Vec<String> = Vec::new();
    for _ in common..rc.len() {
        parts.push("..".into());
    }
    for c in &fc[common..] {
        parts.push(c.as_os_str().to_string_lossy().to_string());
    }
    parts.join("/")
}

/// The earliest of the positions.
fn first(a: u32, others: &[u32]) -> u32 {
    others.iter().copied().fold(a, u32::min)
}

/// Finds the specifiers of `import('…')` and `require('…')` calls.
struct Dynamic {
    found: Vec<String>,
    require: bool,
}

impl<'a> Visit<'a> for Dynamic {
    fn visit_import_expression(&mut self, it: &ImportExpression<'a>) {
        match &it.source {
            Expression::StringLiteral(s) => self.found.push(s.value.to_string()),
            Expression::TemplateLiteral(t) if t.expressions.is_empty() && t.quasis.len() == 1 => {
                if let Some(c) = &t.quasis[0].value.cooked {
                    self.found.push(c.to_string());
                }
            }
            _ => {}
        }
        walk::walk_import_expression(self, it);
    }

    fn visit_call_expression(&mut self, it: &CallExpression<'a>) {
        if self.require && it.arguments.len() == 1 {
            if let (Expression::Identifier(f), Argument::StringLiteral(s)) = (&it.callee, &it.arguments[0]) {
                if f.name == "require" {
                    self.found.push(s.value.to_string());
                }
            }
        }
        walk::walk_call_expression(self, it);
    }
}

fn index(file: &mut File) {
    let program: &'static Program<'static> = file.parsed.program;
    let id = file.id;
    let is_decl = file.is_declaration;
    let mut scope: HashMap<String, Binding> = HashMap::new();
    let mut exports = Exports::default();
    let mut imports: Vec<ImportRef> = Vec::new();
    let mut items: Vec<Item> = Vec::new();
    for st in program.body.iter() {
        let st: &'static Stmt = st;
        let at = st.span().start;
        match st {
            Statement::ImportDeclaration(imp) => {
                let mut used = imp.specifiers.is_none();
                if let Some(specs) = &imp.specifiers {
                    for s in specs {
                        let (local, kind, type_only) = match s {
                            ImportDeclarationSpecifier::ImportSpecifier(x) => (
                                x.local.name.to_string(),
                                ImportKind::Named(module_export_name(&x.imported)),
                                x.import_kind.is_type(),
                            ),
                            ImportDeclarationSpecifier::ImportDefaultSpecifier(x) => {
                                (x.local.name.to_string(), ImportKind::Default, false)
                            }
                            ImportDeclarationSpecifier::ImportNamespaceSpecifier(x) => {
                                (x.local.name.to_string(), ImportKind::Namespace, false)
                            }
                        };
                        let type_only = type_only || imp.import_kind.is_type();
                        if !type_only && file.parsed.value_imports.contains(&local) {
                            used = true;
                        }
                        scope.insert(
                            local,
                            Binding::Import(ImportBinding {
                                spec: imp.source.value.to_string(),
                                kind,
                                type_only,
                            }),
                        );
                    }
                }
                imports.push(ImportRef {
                    spec: imp.source.value.to_string(),
                    type_only: imp.import_kind.is_type(),
                    used,
                });
                items.push(Item {
                    stmt: st,
                    kind: ItemKind::Import,
                    start: at,
                });
            }
            Statement::TSImportEqualsDeclaration(i) => {
                add_decl(
                    &mut scope,
                    i.id.name.as_str(),
                    Decl {
                        file: id,
                        kind: DeclKind::Other("ImportEqualsDeclaration"),
                        start: at,
                        ambient: is_decl,
                    },
                );
                items.push(Item {
                    stmt: st,
                    kind: ItemKind::Import,
                    start: at,
                });
            }
            Statement::ExportAllDeclaration(e) => {
                imports.push(ImportRef {
                    spec: e.source.value.to_string(),
                    type_only: e.export_kind.is_type(),
                    used: true,
                });
                if !e.export_kind.is_type() {
                    match &e.exported {
                        Some(name) => {
                            exports
                                .own
                                .entry(module_export_name(name))
                                .or_insert(ExportEntry::NamespaceFrom {
                                    spec: e.source.value.to_string(),
                                });
                        }
                        None => exports.stars.push(e.source.value.to_string()),
                    }
                }
                items.push(Item {
                    stmt: st,
                    kind: ItemKind::ExportList,
                    start: at,
                });
            }
            Statement::ExportFromDeclaration(e) => {
                imports.push(ImportRef {
                    spec: e.source.value.to_string(),
                    type_only: e.export_kind.is_type(),
                    used: true,
                });
                if !e.export_kind.is_type() {
                    for s in e.specifiers.iter() {
                        if s.export_kind.is_type() {
                            continue;
                        }
                        exports
                            .own
                            .entry(module_export_name(&s.exported))
                            .or_insert(ExportEntry::From {
                                spec: e.source.value.to_string(),
                                name: module_export_name(&s.local),
                            });
                    }
                }
                items.push(Item {
                    stmt: st,
                    kind: ItemKind::ExportList,
                    start: at,
                });
            }
            Statement::ExportNamedDeclaration(e) => {
                if !e.export_kind.is_type() {
                    for s in e.specifiers.iter() {
                        if s.export_kind.is_type() {
                            continue;
                        }
                        exports
                            .own
                            .entry(module_export_name(&s.exported))
                            .or_insert(ExportEntry::Spec(module_export_name(&s.local)));
                    }
                }
                items.push(Item {
                    stmt: st,
                    kind: ItemKind::ExportList,
                    start: at,
                });
            }
            Statement::ExportDeclaration(e) => {
                let kind = bind_declaration(id, is_decl, &e.declaration, at, &mut scope, &mut exports);
                items.push(Item {
                    stmt: st,
                    kind,
                    start: at,
                });
            }
            Statement::ExportDefaultDeclaration(e) => {
                let kind = match &e.declaration {
                    ExportDefaultDeclarationKind::FunctionDeclaration(f) => {
                        let start = first(e.span.start, &[f.span.start]);
                        let decl = Decl {
                            file: id,
                            kind: DeclKind::Function(f),
                            start,
                            ambient: is_decl || (f.body.is_none() && f.declare),
                        };
                        match &f.id {
                            Some(i) => {
                                add_decl(&mut scope, i.name.as_str(), decl);
                                exports
                                    .own
                                    .entry("default".into())
                                    .or_insert(ExportEntry::Own(i.name.to_string()));
                            }
                            None => {
                                exports.own.entry("default".into()).or_insert(ExportEntry::Decl(decl));
                            }
                        }
                        ItemKind::Function
                    }
                    ExportDefaultDeclarationKind::ClassDeclaration(c) => {
                        let start = first(e.span.start, &[c.span.start, decorators_start(c)]);
                        let decl = Decl {
                            file: id,
                            kind: DeclKind::Class(c),
                            start,
                            ambient: is_decl,
                        };
                        match &c.id {
                            Some(i) => {
                                add_decl(&mut scope, i.name.as_str(), decl);
                                exports
                                    .own
                                    .entry("default".into())
                                    .or_insert(ExportEntry::Own(i.name.to_string()));
                            }
                            None => {
                                exports.own.entry("default".into()).or_insert(ExportEntry::Decl(decl));
                            }
                        }
                        ItemKind::Class(decl, c)
                    }
                    ExportDefaultDeclarationKind::TSInterfaceDeclaration(_) => ItemKind::TypeOnly,
                    other => {
                        let expr: &'static Ex = other.to_expression();
                        let decl = Decl {
                            file: id,
                            kind: DeclKind::ExportAssign(expr),
                            start: e.span.start,
                            ambient: is_decl,
                        };
                        if let Expression::Identifier(i) = expr {
                            exports.own.entry("default".into()).or_insert(ExportEntry::DefaultName {
                                name: i.name.to_string(),
                                decl,
                            });
                        } else {
                            exports.own.entry("default".into()).or_insert(ExportEntry::Decl(decl));
                        }
                        ItemKind::ExportAssign(decl)
                    }
                };
                items.push(Item {
                    stmt: st,
                    kind,
                    start: at,
                });
            }
            Statement::TSExportAssignment(e) => {
                let decl = Decl {
                    file: id,
                    kind: DeclKind::ExportAssign(&e.expression),
                    start: at,
                    ambient: is_decl,
                };
                exports.own.entry("export=".into()).or_insert(ExportEntry::Decl(decl));
                items.push(Item {
                    stmt: st,
                    kind: ItemKind::ExportAssign(decl),
                    start: at,
                });
            }
            Statement::TSNamespaceExportDeclaration(_) => {
                items.push(Item {
                    stmt: st,
                    kind: ItemKind::TypeOnly,
                    start: at,
                });
            }
            Statement::ExpressionStatement(e) if matches!(e.expression, Expression::StringLiteral(_)) => {
                items.push(Item {
                    stmt: st,
                    kind: ItemKind::Directive,
                    start: at,
                });
            }
            Statement::EmptyStatement(_) => items.push(Item {
                stmt: st,
                kind: ItemKind::TypeOnly,
                start: at,
            }),
            other => {
                if let Some(d) = other.as_declaration() {
                    let d: &'static Declaration<'static> = d;
                    let kind = bind_declaration(id, is_decl, d, d.span().start, &mut scope, &mut exports_sink());
                    items.push(Item {
                        stmt: st,
                        kind,
                        start: at,
                    });
                } else {
                    items.push(Item {
                        stmt: st,
                        kind: ItemKind::Other,
                        start: at,
                    });
                }
            }
        }
    }
    // What a top-level declaration of the file exports by name needs the scope; entries are resolved when read.
    let mut dynamic = Dynamic {
        found: Vec::new(),
        require: file.lang == Language::JavaScript,
    };
    dynamic.visit_program(program);
    file.dynamic = dynamic.found;
    file.scope = scope;
    file.exports = exports;
    file.imports = imports;
    file.items = items;
}

/// A sink for the exports a declaration that is not exported makes: none.
fn exports_sink() -> Exports {
    Exports::default()
}

fn decorators_start(c: &Class<'_>) -> u32 {
    c.decorators.first().map_or(u32::MAX, |d| d.span.start)
}

fn add_decl(scope: &mut HashMap<String, Binding>, name: &str, d: Decl) {
    match scope.entry(name.to_string()) {
        std::collections::hash_map::Entry::Occupied(mut e) => match e.get_mut() {
            Binding::Decls(v) => v.push(d),
            Binding::Import(_) => {
                e.insert(Binding::Decls(vec![d]));
            }
        },
        std::collections::hash_map::Entry::Vacant(e) => {
            e.insert(Binding::Decls(vec![d]));
        }
    }
}

/// Removes the parentheses around an expression (the parser keeps none; kept for symmetry with callers).
pub fn strip_parens<'a, 'b>(e: &'b Expression<'a>) -> &'b Expression<'a> {
    e
}

/// The names a binding pattern declares, with where each one starts, in source order.
pub fn pattern_names(p: &'static BindingPattern<'static>, out: &mut Vec<(&'static str, u32)>) {
    match p {
        BindingPattern::BindingIdentifier(i) => out.push((i.name.as_str(), i.span.start)),
        BindingPattern::ObjectPattern(o) => {
            for prop in o.properties.iter() {
                names_of_value(&prop.value, prop.span.start, out);
            }
            if let Some(r) = &o.rest {
                rest_names(r, out);
            }
        }
        BindingPattern::ArrayPattern(a) => {
            for el in a.elements.iter().flatten() {
                pattern_names(el, out);
            }
            if let Some(r) = &a.rest {
                rest_names(r, out);
            }
        }
        BindingPattern::AssignmentPattern(a) => pattern_names(&a.left, out),
    }
}

fn rest_names(r: &'static BindingRestElement<'static>, out: &mut Vec<(&'static str, u32)>) {
    let before = out.len();
    pattern_names(&r.argument, out);
    // A rest element starts at its `...`.
    if let Some(first) = out.get_mut(before) {
        first.1 = r.span.start;
    }
}

/// The first name of a property's value starts where the property does (`{ a: b }` is one binding element).
fn names_of_value(p: &'static BindingPattern<'static>, start: u32, out: &mut Vec<(&'static str, u32)>) {
    let before = out.len();
    pattern_names(p, out);
    if let Some(first) = out.get_mut(before) {
        if matches!(
            p,
            BindingPattern::BindingIdentifier(_) | BindingPattern::AssignmentPattern(_)
        ) {
            first.1 = start;
        }
    }
}

/// Binds the names a declaration introduces at the top level, and exports them when the statement says so.
fn bind_declaration(
    id: FileId,
    is_decl: bool,
    d: &'static Declaration<'static>,
    start: u32,
    scope: &mut HashMap<String, Binding>,
    exports: &mut Exports,
) -> ItemKind {
    let mut export = |name: &str| {
        exports
            .own
            .entry(name.to_string())
            .or_insert(ExportEntry::Own(name.to_string()));
    };
    match d {
        Declaration::VariableDeclaration(v) => {
            let mut decls = Vec::new();
            for decl in v.declarations.iter() {
                let ambient = v.declare || is_decl;
                let item = Decl {
                    file: id,
                    kind: DeclKind::Var(decl, v.kind),
                    start: decl.id.span().start,
                    ambient,
                };
                let mut names = Vec::new();
                match &decl.id {
                    BindingPattern::BindingIdentifier(i) => {
                        add_decl(scope, i.name.as_str(), item);
                        export(i.name.as_str());
                    }
                    pattern => {
                        let mut found = Vec::new();
                        pattern_names(pattern, &mut found);
                        for (name, at) in found {
                            let bd = Decl {
                                file: id,
                                kind: DeclKind::Binding { root: decl, name },
                                start: at,
                                ambient,
                            };
                            add_decl(scope, name, bd);
                            export(name);
                            names.push(bd);
                        }
                    }
                }
                decls.push(VarItem { decl: item, names });
            }
            ItemKind::Var {
                declare: v.declare,
                decls,
            }
        }
        Declaration::FunctionDeclaration(f) => {
            if let Some(i) = &f.id {
                let start = first(start, &[f.span.start]);
                add_decl(
                    scope,
                    i.name.as_str(),
                    Decl {
                        file: id,
                        kind: DeclKind::Function(f),
                        start,
                        ambient: is_decl || f.declare,
                    },
                );
                export(i.name.as_str());
            }
            ItemKind::Function
        }
        Declaration::ClassDeclaration(c) => {
            let start = first(start, &[c.span.start, decorators_start(c)]);
            let decl = Decl {
                file: id,
                kind: DeclKind::Class(c),
                start,
                ambient: is_decl || c.declare,
            };
            if let Some(i) = &c.id {
                add_decl(scope, i.name.as_str(), decl);
                export(i.name.as_str());
            }
            ItemKind::Class(decl, c)
        }
        Declaration::TSEnumDeclaration(e) => {
            let decl = Decl {
                file: id,
                kind: DeclKind::Enum(e),
                start: first(start, &[e.span.start]),
                ambient: is_decl || e.declare,
            };
            add_decl(scope, e.id.name.as_str(), decl);
            export(e.id.name.as_str());
            ItemKind::Enum(decl)
        }
        Declaration::TSInterfaceDeclaration(i) => {
            add_decl(
                scope,
                i.id.name.as_str(),
                Decl {
                    file: id,
                    kind: DeclKind::Other("InterfaceDeclaration"),
                    start,
                    ambient: true,
                },
            );
            ItemKind::TypeOnly
        }
        Declaration::TSTypeAliasDeclaration(t) => {
            add_decl(
                scope,
                t.id.name.as_str(),
                Decl {
                    file: id,
                    kind: DeclKind::Other("TypeAliasDeclaration"),
                    start,
                    ambient: true,
                },
            );
            ItemKind::TypeOnly
        }
        Declaration::TSNamespaceDeclaration(n) => {
            add_decl(
                scope,
                n.id.name.as_str(),
                Decl {
                    file: id,
                    kind: DeclKind::Other("ModuleDeclaration"),
                    start,
                    ambient: is_decl || n.declare,
                },
            );
            ItemKind::TypeOnly
        }
        Declaration::TSImportEqualsDeclaration(i) => {
            add_decl(
                scope,
                i.id.name.as_str(),
                Decl {
                    file: id,
                    kind: DeclKind::Other("ImportEqualsDeclaration"),
                    start,
                    ambient: is_decl,
                },
            );
            ItemKind::Import
        }
        Declaration::TSExternalModuleDeclaration(_) | Declaration::TSGlobalDeclaration(_) => ItemKind::TypeOnly,
    }
}

/// The set of files a library or app program reads, by path.
pub type PathSet = HashSet<PathBuf>;
