//! A source file read and parsed: its language, its syntax tree and symbols, and where things are in it.
//!
//! The parser is oxc. Its spans are UTF-8 byte offsets, which is what a function's `src` range in a program
//! holds, so no conversion is needed for the program format; line numbers count the line breaks JavaScript
//! does (`\n`, `\r\n`, `\r`, U+2028 and U+2029).

use oxc_allocator::Allocator;
use oxc_ast::ast::{
    ArrowFunctionExpression, BindingIdentifier, Function, FunctionType, IdentifierReference, Program, StaticBlock,
};
use oxc_ast_visit::{walk, Visit};
use oxc_diagnostics::OxcDiagnostic;
use oxc_parser::{ParseOptions, Parser};
use oxc_semantic::SemanticBuilder;
use oxc_span::SourceType;
use oxc_syntax::scope::ScopeFlags;
use std::path::Path;

/// What a file is, from its extension, as TypeScript's own program reads it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Language {
    /// `.ts`, `.mts`, `.cts`
    TypeScript,
    /// `.tsx`
    Tsx,
    /// `.js`, `.mjs`, `.cjs`, `.jsx`
    JavaScript,
    /// `.json`
    Json,
    /// A stylesheet, an image, anything else an app imports for its effect only.
    Asset,
}

impl Language {
    pub fn of(path: &Path) -> Language {
        let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
        let ext = name.rsplit_once('.').map(|(_, e)| e).unwrap_or("");
        match ext {
            "ts" | "mts" | "cts" => Language::TypeScript,
            "tsx" => Language::Tsx,
            "js" | "mjs" | "cjs" | "jsx" => Language::JavaScript,
            "json" => Language::Json,
            _ => Language::Asset,
        }
    }

    /// Whether the file is code: something the translation reads statements from.
    pub fn is_code(self) -> bool {
        matches!(self, Language::TypeScript | Language::Tsx | Language::JavaScript)
    }
}

/// A type declaration file (`x.d.ts`, `x.d.mts`, `x.d.cts`): it describes code and is never code itself.
pub fn is_declaration_file(path: &Path) -> bool {
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
    [".d.ts", ".d.mts", ".d.cts"].iter().any(|e| name.ends_with(e))
}

/// Where each line of a text starts, to turn a byte offset into a line number.
pub struct LineIndex {
    starts: Vec<u32>,
}

impl LineIndex {
    pub fn new(text: &str) -> LineIndex {
        let mut starts = vec![0u32];
        let bytes = text.as_bytes();
        let mut i = 0;
        while i < bytes.len() {
            match bytes[i] {
                b'\n' => starts.push(i as u32 + 1),
                b'\r' => {
                    if bytes.get(i + 1) == Some(&b'\n') {
                        i += 1;
                    }
                    starts.push(i as u32 + 1);
                }
                // U+2028 and U+2029 are E2 80 A8 and E2 80 A9.
                0xE2 if bytes.get(i + 1) == Some(&0x80) && matches!(bytes.get(i + 2), Some(0xA8 | 0xA9)) => {
                    i += 2;
                    starts.push(i as u32 + 1);
                }
                _ => {}
            }
            i += 1;
        }
        LineIndex { starts }
    }

    /// The line, counted from 1, that holds a byte offset.
    pub fn line(&self, offset: u32) -> u32 {
        match self.starts.binary_search(&offset) {
            Ok(n) => n as u32 + 1,
            Err(n) => n as u32,
        }
    }
}

/// A syntax error, with where it is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SyntaxError {
    pub message: String,
    /// The byte offset of the first thing the error points at.
    pub at: u32,
    /// How many bytes it covers.
    pub len: u32,
}

impl SyntaxError {
    fn of(d: &OxcDiagnostic) -> SyntaxError {
        let label = d.labels.first();
        SyntaxError {
            message: d.message.to_string(),
            at: label.map_or(0, |l| l.offset()),
            len: label.map_or(0, |l| l.len()),
        }
    }
}

/// A file parsed: the tree, the symbols and scopes of it, and the errors an engine would refuse it for.
pub struct Parsed<'a> {
    pub program: &'a Program<'a>,
    pub lines: LineIndex,
    /// Every syntax error, and the early errors semantic analysis finds (a name declared twice, `break`
    /// outside a loop). A type error is not among them: a valid program with a type error translates.
    pub errors: Vec<SyntaxError>,
    /// An `import` or `export` statement, or `import.meta`: what makes a file a module and not a script.
    pub module_syntax: bool,
    /// The local names of the imports something reads as a value: the rest are used as types only, or not at all,
    /// and a compiler that drops types drops the import with them.
    pub value_imports: std::collections::HashSet<String>,
    /// Span starts of named function expressions that read their own name.
    pub self_named: std::collections::HashSet<u32>,
}

/// Parses `text` as the file at `path` is read by TypeScript with `allowJs`: a `.js` file may hold JSX, a file
/// that has an `import` or `export` is a module, and one that has none is a script.
///
/// The tree is placed in `allocator`, which owns everything the result borrows.
pub fn parse<'a>(allocator: &'a Allocator, path: &Path, text: &'a str) -> Parsed<'a> {
    let source_type = source_type(path);
    let mut ret = parse_as(allocator, text, source_type);
    // TypeScript reads a `.js` file with its own grammar, and type annotations are not a syntax error to it
    // (a library may ship Flow-typed sources: `function f(x: string) {}`): a file the JavaScript grammar
    // refuses is read once more as TypeScript, and kept only if that one accepts it.
    if ret.diagnostics.has_errors() && Language::of(path) == Language::JavaScript {
        let again = parse_as(allocator, text, source_type.with_typescript(true).with_jsx(true));
        if !again.diagnostics.has_errors() {
            ret = again;
        }
    }
    let has_module_syntax = ret.module_record.has_module_syntax;
    let mut errors: Vec<SyntaxError> = ret.diagnostics.errors().map(SyntaxError::of).collect();
    let program: &'a Program<'a> = allocator.alloc(ret.program);
    let built = SemanticBuilder::new_compiler().build(program);
    errors.extend(built.diagnostics.errors().map(SyntaxError::of));
    let value_imports = value_imports(program, &built.semantic);
    let self_named = self_named(program, &built.semantic);
    let valid = ValidAwaitNames::of(program);
    errors.retain(|e| !(e.message == "The keyword 'await' is reserved" && valid.contains(&e.at)));
    errors.sort_by_key(|e| e.at);
    errors.dedup();
    Parsed {
        program,
        lines: LineIndex::new(text),
        errors,
        module_syntax: has_module_syntax,
        value_imports,
        self_named,
    }
}

fn self_named(program: &Program<'_>, semantic: &oxc_semantic::Semantic<'_>) -> std::collections::HashSet<u32> {
    use oxc_ast_visit::{walk, Visit};
    use oxc_syntax::scope::ScopeFlags;
    struct V<'s> {
        scoping: &'s oxc_semantic::Scoping,
        out: std::collections::HashSet<u32>,
    }
    impl<'a, 's> Visit<'a> for V<'s> {
        fn visit_function(&mut self, it: &oxc_ast::ast::Function<'a>, flags: ScopeFlags) {
            if it.r#type == oxc_ast::ast::FunctionType::FunctionExpression {
                if let Some(id) = &it.id {
                    if let Some(sym) = id.symbol_id.get() {
                        if self.scoping.get_resolved_references(sym).next().is_some() {
                            self.out.insert(it.span.start);
                        }
                    }
                }
            }
            walk::walk_function(self, it, flags);
        }
    }
    let mut v = V {
        scoping: semantic.scoping(),
        out: Default::default(),
    };
    v.visit_program(program);
    v.out
}

fn value_imports(program: &Program<'_>, semantic: &oxc_semantic::Semantic<'_>) -> std::collections::HashSet<String> {
    let mut used = std::collections::HashSet::new();
    let scoping = semantic.scoping();
    for st in program.body.iter() {
        let oxc_ast::ast::Statement::ImportDeclaration(imp) = st else {
            continue;
        };
        let Some(specs) = &imp.specifiers else { continue };
        for spec in specs {
            let local = match spec {
                oxc_ast::ast::ImportDeclarationSpecifier::ImportSpecifier(x) => &x.local,
                oxc_ast::ast::ImportDeclarationSpecifier::ImportDefaultSpecifier(x) => &x.local,
                oxc_ast::ast::ImportDeclarationSpecifier::ImportNamespaceSpecifier(x) => &x.local,
            };
            let Some(id) = local.symbol_id.get() else { continue };
            if scoping.get_resolved_references(id).any(|r| !r.is_type()) {
                used.insert(local.name.to_string());
            }
        }
    }
    used
}

fn parse_as<'a>(allocator: &'a Allocator, text: &'a str, source_type: SourceType) -> oxc_parser::ParserReturn<'a> {
    Parser::new(allocator, text, source_type)
        .with_options(ParseOptions {
            parse_regular_expression: true,
            preserve_parens: false,
            ..ParseOptions::default()
        })
        .parse()
}

/// The source type of a file: its language, and whether it is a module, a script, or decided by what it holds.
pub fn source_type(path: &Path) -> SourceType {
    let language = Language::of(path);
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
    let base = match language {
        Language::TypeScript => SourceType::ts(),
        Language::Tsx => SourceType::tsx(),
        _ => SourceType::jsx(),
    };
    // `.cjs` and `.cts` are always scripts, `.mjs` and `.mts` always modules; the rest is told by what they hold.
    let base = if name.ends_with(".cjs") || name.ends_with(".cts") {
        base.with_commonjs(true)
    } else if name.ends_with(".mjs") || name.ends_with(".mts") {
        base.with_module(true)
    } else {
        base.with_unambiguous(true)
    };
    if is_declaration_file(path) {
        base.with_typescript_definition(true)
    } else {
        base
    }
}

/// Where the parser is wrong about `await`: it refuses the name inside any function nested in a class static
/// block, but only the static block's own code may not use it (`class C { static { (function await() {}); } }`
/// is a valid program, found by Test262). The offsets of the names that are fine.
struct ValidAwaitNames {
    stack: Vec<Frame>,
    skip: Option<u32>,
    valid: Vec<u32>,
}

#[derive(Clone, Copy)]
enum Frame {
    StaticBlock,
    /// A function or an arrow: it has its own `await`, a name unless it is async.
    Function {
        is_async: bool,
    },
}

impl ValidAwaitNames {
    fn of(program: &Program) -> Vec<u32> {
        let mut v = ValidAwaitNames {
            stack: Vec::new(),
            skip: None,
            valid: Vec::new(),
        };
        v.visit_program(program);
        v.valid
    }

    /// An `await` that stands in a plain function inside a static block, and not in the static block itself.
    fn check(&mut self, start: u32) {
        if self.skip == Some(start) {
            return;
        }
        let innermost = self.stack.last();
        if matches!(innermost, Some(Frame::Function { is_async: false }))
            && self.stack.iter().any(|f| matches!(f, Frame::StaticBlock))
        {
            self.valid.push(start);
        }
    }
}

impl<'a> Visit<'a> for ValidAwaitNames {
    fn visit_identifier_reference(&mut self, it: &IdentifierReference<'a>) {
        if it.name == "await" {
            self.check(it.span.start);
        }
    }

    fn visit_binding_identifier(&mut self, it: &BindingIdentifier<'a>) {
        if it.name == "await" {
            self.check(it.span.start);
        }
    }

    fn visit_static_block(&mut self, it: &StaticBlock<'a>) {
        self.stack.push(Frame::StaticBlock);
        walk::walk_static_block(self, it);
        self.stack.pop();
    }

    fn visit_function(&mut self, it: &Function<'a>, flags: ScopeFlags) {
        // A declaration's name belongs to the scope around it; an expression's, to the function.
        let previous = self.skip;
        if let (Some(id), FunctionType::FunctionDeclaration) = (&it.id, it.r#type) {
            if id.name == "await" {
                self.skip = None;
                self.check(id.span.start);
            }
            self.skip = Some(id.span.start);
        }
        self.stack.push(Frame::Function { is_async: it.r#async });
        walk::walk_function(self, it, flags);
        self.stack.pop();
        self.skip = previous;
    }

    fn visit_arrow_function_expression(&mut self, it: &ArrowFunctionExpression<'a>) {
        // Like a function, an arrow is a boundary the rule against the name does not cross.
        self.stack.push(Frame::Function { is_async: it.r#async });
        walk::walk_arrow_function_expression(self, it);
        self.stack.pop();
    }
}
