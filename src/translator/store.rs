//! The files of a translation: each read once, parsed, and indexed by what the rest of the translator asks of
//! it: the names its top level declares, what it imports, and what it exports.
//!
//! A file is leaked: its syntax tree is borrowed for the rest of the process by the declarations queued for
//! translation, which TypeScript's translator also holds until it is done.

use indexmap::IndexMap;
use oxc_allocator::Allocator;
use oxc_ast::ast::*;
use oxc_span::GetSpan;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

use super::source::{is_declaration_file, parse, Language, Parsed};

pub type FileId = usize;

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
        start: u32,
    },
    Enum(&'static TSEnumDeclaration<'static>),
    /// `export default <expression>` and `export = <expression>`.
    ExportAssign(&'static Expression<'static>),
    /// Declarations that are types or namespaces, which have no value to read; named by their syntax kind.
    Other(&'static str),
}

#[derive(Clone, Copy)]
pub struct Decl {
    pub file: FileId,
    pub kind: DeclKind,
    /// Where TypeScript says the node starts: its first token, including `export`, modifiers and decorators.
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
    /// The statement the import is in, for where it is.
    pub start: u32,
}

#[derive(Clone)]
pub enum Binding {
    Import(ImportBinding),
    /// The declarations of one name, in source order.
    Decls(Vec<Decl>),
}

#[derive(Clone)]
pub enum ExportEntry {
    /// `export { a as b }`, `export function a`, `export default a`: the local name.
    Local(String),
    /// `export default <expression or anonymous declaration>`, `export =`.
    Decl(Decl),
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
    /// Every `import` and `export … from` specifier in order, with its kind.
    pub imports: Vec<ImportRef>,
}

#[derive(Clone)]
pub struct ImportRef {
    pub spec: String,
    pub type_only: bool,
    pub export: bool,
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

    /// The file at `path`, read and parsed on first use.
    pub fn load(&mut self, path: &Path) -> Option<&'static File> {
        if let Some(f) = self.find(path) {
            return Some(f);
        }
        let text = std::fs::read_to_string(path).ok()?;
        let text: &'static str = Box::leak(text.into_boxed_str());
        let lang = Language::of(path);
        let allocator: &'static Allocator = Box::leak(Box::new(Allocator::default()));
        let parsed = if lang.is_code() {
            parse(allocator, path, text)
        } else {
            parse(allocator, Path::new("empty.js"), "")
        };
        let id = self.files.len();
        let rel = relative(&self.root, path);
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
            imports: Vec::new(),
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

fn start_of(span_start: u32, others: &[u32]) -> u32 {
    others.iter().copied().fold(span_start, u32::min)
}

fn index(file: &mut File) {
    let program: &'static Program<'static> = file.parsed.program;
    let id = file.id;
    let is_decl = file.is_declaration;
    let mut scope: HashMap<String, Binding> = HashMap::new();
    let mut exports = Exports::default();
    let mut imports: Vec<ImportRef> = Vec::new();
    let add = |scope: &mut HashMap<String, Binding>, name: &str, d: Decl| match scope.entry(name.to_string()) {
        std::collections::hash_map::Entry::Occupied(mut e) => {
            if let Binding::Decls(v) = e.get_mut() {
                v.push(d);
            }
        }
        std::collections::hash_map::Entry::Vacant(e) => {
            e.insert(Binding::Decls(vec![d]));
        }
    };
    for st in program.body.iter() {
        match st {
            Statement::ImportDeclaration(imp) => {
                imports.push(ImportRef {
                    spec: imp.source.value.to_string(),
                    type_only: imp.import_kind.is_type(),
                    export: false,
                });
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
                        scope.insert(
                            local,
                            Binding::Import(ImportBinding {
                                spec: imp.source.value.to_string(),
                                kind,
                                type_only: type_only || imp.import_kind.is_type(),
                                start: imp.span.start,
                            }),
                        );
                    }
                }
            }
            Statement::ExportAllDeclaration(e) => {
                imports.push(ImportRef {
                    spec: e.source.value.to_string(),
                    type_only: e.export_kind.is_type(),
                    export: true,
                });
                if !e.export_kind.is_type() {
                    match &e.exported {
                        Some(name) => {
                            exports.own.insert(
                                module_export_name(name),
                                ExportEntry::NamespaceFrom {
                                    spec: e.source.value.to_string(),
                                },
                            );
                        }
                        None => exports.stars.push(e.source.value.to_string()),
                    }
                }
            }
            Statement::ExportFromDeclaration(e) => {
                imports.push(ImportRef {
                    spec: e.source.value.to_string(),
                    type_only: e.export_kind.is_type(),
                    export: true,
                });
                if !e.export_kind.is_type() {
                    for s in e.specifiers.iter() {
                        if s.export_kind.is_type() {
                            continue;
                        }
                        exports.own.insert(
                            module_export_name(&s.exported),
                            ExportEntry::From {
                                spec: e.source.value.to_string(),
                                name: module_export_name(&s.local),
                            },
                        );
                    }
                }
            }
            Statement::ExportNamedDeclaration(e) => {
                if !e.export_kind.is_type() {
                    for s in e.specifiers.iter() {
                        if s.export_kind.is_type() {
                            continue;
                        }
                        exports.own.insert(
                            module_export_name(&s.exported),
                            ExportEntry::Local(module_export_name(&s.local)),
                        );
                    }
                }
            }
            Statement::ExportDeclaration(e) => {
                let names = bind_declaration(id, is_decl, &e.declaration, e.span.start, &mut scope, &add);
                for n in names {
                    exports.own.entry(n.clone()).or_insert(ExportEntry::Local(n));
                }
            }
            Statement::ExportDefaultDeclaration(e) => match &e.declaration {
                ExportDefaultDeclarationKind::FunctionDeclaration(f) => {
                    let start = start_of(e.span.start, &[f.span.start]);
                    let decl = Decl {
                        file: id,
                        kind: DeclKind::Function(f),
                        start,
                        ambient: is_decl || f.body.is_none() && f.declare,
                    };
                    match &f.id {
                        Some(i) => {
                            add(&mut scope, i.name.as_str(), decl);
                            exports
                                .own
                                .insert("default".into(), ExportEntry::Local(i.name.to_string()));
                        }
                        None => {
                            exports.own.insert("default".into(), ExportEntry::Decl(decl));
                        }
                    }
                }
                ExportDefaultDeclarationKind::ClassDeclaration(c) => {
                    let start = start_of(
                        e.span.start,
                        &[c.span.start, c.decorators.first().map_or(u32::MAX, |d| d.span.start)],
                    );
                    let decl = Decl {
                        file: id,
                        kind: DeclKind::Class(c),
                        start,
                        ambient: is_decl,
                    };
                    match &c.id {
                        Some(i) => {
                            add(&mut scope, i.name.as_str(), decl);
                            exports
                                .own
                                .insert("default".into(), ExportEntry::Local(i.name.to_string()));
                        }
                        None => {
                            exports.own.insert("default".into(), ExportEntry::Decl(decl));
                        }
                    }
                }
                ExportDefaultDeclarationKind::TSInterfaceDeclaration(_) => {}
                other => {
                    let expr = other.to_expression();
                    let inner = strip_parens(expr);
                    if let Expression::Identifier(i) = inner {
                        exports
                            .own
                            .insert("default".into(), ExportEntry::Local(i.name.to_string()));
                    } else {
                        let decl = Decl {
                            file: id,
                            kind: DeclKind::ExportAssign(expr),
                            start: e.span.start,
                            ambient: is_decl,
                        };
                        exports.own.insert("default".into(), ExportEntry::Decl(decl));
                    }
                }
            },
            Statement::TSExportAssignment(e) => {
                let decl = Decl {
                    file: id,
                    kind: DeclKind::ExportAssign(&e.expression),
                    start: e.span.start,
                    ambient: is_decl,
                };
                exports.own.insert("export=".into(), ExportEntry::Decl(decl));
            }
            other => {
                if let Some(d) = other.as_declaration() {
                    bind_declaration(id, is_decl, d, d.span().start, &mut scope, &add);
                }
            }
        }
    }
    file.scope = scope;
    file.exports = exports;
    file.imports = imports;
}

/// Removes the parentheses around an expression.
pub fn strip_parens<'a, 'b>(mut e: &'b Expression<'a>) -> &'b Expression<'a> {
    while let Expression::ParenthesizedExpression(p) = e {
        e = &p.expression;
    }
    e
}

/// The names a binding pattern declares, with where each one starts, in source order.
pub fn pattern_names(p: &'static BindingPattern<'static>, out: &mut Vec<(&'static str, u32)>) {
    match p {
        BindingPattern::BindingIdentifier(i) => out.push((i.name.as_str(), i.span.start)),
        BindingPattern::ObjectPattern(o) => {
            for prop in o.properties.iter() {
                pattern_names_at(&prop.value, prop.span.start, out);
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
fn pattern_names_at(p: &'static BindingPattern<'static>, start: u32, out: &mut Vec<(&'static str, u32)>) {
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

type AddDecl = dyn Fn(&mut HashMap<String, Binding>, &str, Decl);

/// Binds the names a declaration introduces at the top level; returns them (what an `export` exports).
fn bind_declaration(
    id: FileId,
    is_decl: bool,
    d: &'static Declaration<'static>,
    start: u32,
    scope: &mut HashMap<String, Binding>,
    add: &AddDecl,
) -> Vec<String> {
    let mut names = Vec::new();
    match d {
        Declaration::VariableDeclaration(v) => {
            for decl in v.declarations.iter() {
                match &decl.id {
                    BindingPattern::BindingIdentifier(i) => {
                        add(
                            scope,
                            i.name.as_str(),
                            Decl {
                                file: id,
                                kind: DeclKind::Var(decl, v.kind),
                                start: decl.span.start,
                                ambient: v.declare || is_decl,
                            },
                        );
                        names.push(i.name.to_string());
                    }
                    pattern => {
                        let mut found = Vec::new();
                        pattern_names(pattern, &mut found);
                        for (name, at) in found {
                            add(
                                scope,
                                name,
                                Decl {
                                    file: id,
                                    kind: DeclKind::Binding {
                                        root: decl,
                                        name,
                                        start: at,
                                    },
                                    start: at,
                                    ambient: v.declare || is_decl,
                                },
                            );
                            names.push(name.to_string());
                        }
                    }
                }
            }
        }
        Declaration::FunctionDeclaration(f) => {
            if let Some(i) = &f.id {
                let start = start_of(start, &[f.span.start]);
                add(
                    scope,
                    i.name.as_str(),
                    Decl {
                        file: id,
                        kind: DeclKind::Function(f),
                        start,
                        ambient: is_decl || f.declare,
                    },
                );
                names.push(i.name.to_string());
            }
        }
        Declaration::ClassDeclaration(c) => {
            if let Some(i) = &c.id {
                let start = start_of(
                    start,
                    &[c.span.start, c.decorators.first().map_or(u32::MAX, |x| x.span.start)],
                );
                add(
                    scope,
                    i.name.as_str(),
                    Decl {
                        file: id,
                        kind: DeclKind::Class(c),
                        start,
                        ambient: is_decl || c.declare,
                    },
                );
                names.push(i.name.to_string());
            }
        }
        Declaration::TSEnumDeclaration(e) => {
            add(
                scope,
                e.id.name.as_str(),
                Decl {
                    file: id,
                    kind: DeclKind::Enum(e),
                    start: start_of(start, &[e.span.start]),
                    ambient: is_decl || e.declare,
                },
            );
            names.push(e.id.name.to_string());
        }
        Declaration::TSInterfaceDeclaration(i) => {
            add(
                scope,
                i.id.name.as_str(),
                Decl {
                    file: id,
                    kind: DeclKind::Other("InterfaceDeclaration"),
                    start,
                    ambient: true,
                },
            );
            names.push(i.id.name.to_string());
        }
        Declaration::TSTypeAliasDeclaration(t) => {
            add(
                scope,
                t.id.name.as_str(),
                Decl {
                    file: id,
                    kind: DeclKind::Other("TypeAliasDeclaration"),
                    start,
                    ambient: true,
                },
            );
            names.push(t.id.name.to_string());
        }
        Declaration::TSNamespaceDeclaration(n) => {
            add(
                scope,
                n.id.name.as_str(),
                Decl {
                    file: id,
                    kind: DeclKind::Other("ModuleDeclaration"),
                    start,
                    ambient: is_decl || n.declare,
                },
            );
            names.push(n.id.name.to_string());
        }
        Declaration::TSImportEqualsDeclaration(i) => {
            add(
                scope,
                i.id.name.as_str(),
                Decl {
                    file: id,
                    kind: DeclKind::Other("ImportEqualsDeclaration"),
                    start,
                    ambient: is_decl,
                },
            );
            names.push(i.id.name.to_string());
        }
        Declaration::TSExternalModuleDeclaration(_) | Declaration::TSGlobalDeclaration(_) => {}
    }
    names
}
