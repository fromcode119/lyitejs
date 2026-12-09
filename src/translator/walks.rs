//! Questions about a piece of syntax that need a walk over it: what a function reads, which `var`s it hoists,
//! which names a pattern declares.

use oxc_ast::ast::*;
use oxc_ast_visit::{walk, Visit};
use oxc_syntax::scope::ScopeFlags;
use std::collections::{HashMap, HashSet};

use super::store::{Ex, Stmt};

#[derive(Clone, Copy)]
pub enum FnNode {
    Func(&'static Function<'static>),
    Arrow(&'static ArrowFunctionExpression<'static>),
}

impl FnNode {
    pub fn params(self) -> &'static FormalParameters<'static> {
        match self {
            FnNode::Func(f) => &f.params,
            FnNode::Arrow(a) => &a.params,
        }
    }

    pub fn is_async(self) -> bool {
        match self {
            FnNode::Func(f) => f.r#async,
            FnNode::Arrow(a) => a.r#async,
        }
    }

    pub fn is_generator(self) -> bool {
        match self {
            FnNode::Func(f) => f.generator,
            FnNode::Arrow(_) => false,
        }
    }
}

/// The names a binding pattern declares, in source order.
pub fn declared_names(p: &BindingPattern<'_>, out: &mut Vec<String>) {
    match p {
        BindingPattern::BindingIdentifier(i) => out.push(i.name.to_string()),
        BindingPattern::ObjectPattern(o) => {
            for prop in o.properties.iter() {
                declared_names(&prop.value, out);
            }
            if let Some(r) = &o.rest {
                declared_names(&r.argument, out);
            }
        }
        BindingPattern::ArrayPattern(a) => {
            for el in a.elements.iter().flatten() {
                declared_names(el, out);
            }
            if let Some(r) = &a.rest {
                declared_names(&r.argument, out);
            }
        }
        BindingPattern::AssignmentPattern(a) => declared_names(&a.left, out),
    }
}

pub fn names_of(p: &BindingPattern<'_>) -> Vec<String> {
    let mut v = Vec::new();
    declared_names(p, &mut v);
    v
}

/// The names of all of a function's parameters, in order.
pub fn param_names(params: &FormalParameters<'_>) -> Vec<String> {
    let mut v = Vec::new();
    for p in params.items.iter() {
        declared_names(&p.pattern, &mut v);
    }
    if let Some(r) = &params.rest {
        declared_names(&r.rest.argument, &mut v);
    }
    v
}

/// Whether a function reads its own `arguments`: in its parameters or body, or an arrow inside it, not a nested
/// function.
pub fn reads_arguments(f: FnNode) -> bool {
    struct V(bool);
    impl<'a> Visit<'a> for V {
        fn visit_identifier_reference(&mut self, it: &IdentifierReference<'a>) {
            if it.name == "arguments" {
                self.0 = true;
            }
        }
        fn visit_binding_identifier(&mut self, it: &BindingIdentifier<'a>) {
            if it.name == "arguments" {
                self.0 = true;
            }
        }
        fn visit_property_key(&mut self, it: &PropertyKey<'a>) {
            if let PropertyKey::StaticIdentifier(i) = it {
                if i.name == "arguments" {
                    self.0 = true;
                }
            }
            walk::walk_property_key(self, it);
        }
        fn visit_function(&mut self, _: &Function<'a>, _: ScopeFlags) {}
        fn visit_static_block(&mut self, _: &StaticBlock<'a>) {}
    }
    let mut v = V(false);
    v.visit_formal_parameters(f.params());
    match f {
        FnNode::Func(f) => {
            if let Some(b) = &f.body {
                v.visit_function_body(b);
            }
        }
        FnNode::Arrow(a) => match &a.body {
            ArrowFunctionBody::FunctionBody(b) => v.visit_function_body(b),
            other => {
                if let Some(e) = other.as_expression() {
                    v.visit_expression(e);
                }
            }
        },
    }
    v.0
}

/// The `var` declarations of a function that are not statements of its body itself: inside blocks, loops, a
/// `switch`, a `try`. Functions and classes inside have their own. The names come back in order; the lists
/// themselves are given to `mark`.
pub fn nested_vars(body: &'static [Stmt], mark: &mut dyn FnMut(usize)) -> Vec<String> {
    struct V<'m> {
        names: Vec<String>,
        mark: &'m mut dyn FnMut(usize),
    }
    impl<'a, 'm> Visit<'a> for V<'m> {
        fn visit_variable_declaration(&mut self, it: &VariableDeclaration<'a>) {
            if it.kind == VariableDeclarationKind::Var {
                (self.mark)(it as *const VariableDeclaration<'a> as usize);
                for d in it.declarations.iter() {
                    for n in names_of(&d.id) {
                        if !self.names.contains(&n) {
                            self.names.push(n);
                        }
                    }
                }
            }
            walk::walk_variable_declaration(self, it);
        }
        fn visit_function(&mut self, _: &Function<'a>, _: ScopeFlags) {}
        fn visit_arrow_function_expression(&mut self, _: &ArrowFunctionExpression<'a>) {}
        fn visit_class(&mut self, _: &Class<'a>) {}
    }
    let mut v = V {
        names: Vec::new(),
        mark,
    };
    for s in body {
        // A `var` statement of the body itself belongs to the function's scope already.
        if matches!(s, Statement::VariableDeclaration(_)) {
            continue;
        }
        v.visit_statement(s);
    }
    v.names
}

/// The `var` statements at the top of a function body whose names code above them reads (a function declared
/// earlier, a `typeof`): declared at the function's top as well, so that read finds `undefined`, as hoisting gives.
pub fn read_before(body: &'static [Stmt], mark: &mut dyn FnMut(usize)) -> Vec<String> {
    struct V {
        first: HashMap<String, u32>,
    }
    impl V {
        fn see(&mut self, name: &str, at: u32) {
            let e = self.first.entry(name.to_string()).or_insert(at);
            if at < *e {
                *e = at;
            }
        }
    }
    impl<'a> Visit<'a> for V {
        fn visit_identifier_reference(&mut self, it: &IdentifierReference<'a>) {
            self.see(it.name.as_str(), it.span.start);
        }
        fn visit_function(&mut self, it: &Function<'a>, flags: ScopeFlags) {
            if let Some(id) = &it.id {
                self.see(id.name.as_str(), id.span.start);
            }
            walk::walk_function(self, it, flags);
        }
        fn visit_class(&mut self, it: &Class<'a>) {
            if let Some(id) = &it.id {
                self.see(id.name.as_str(), id.span.start);
            }
            walk::walk_class(self, it);
        }
    }
    let mut v = V { first: HashMap::new() };
    for s in body {
        v.visit_statement(s);
    }
    let functions: HashSet<String> = body
        .iter()
        .filter_map(|s| match s {
            Statement::FunctionDeclaration(f) => f.id.as_ref().map(|i| i.name.to_string()),
            _ => None,
        })
        .collect();
    let mut names: Vec<String> = Vec::new();
    for st in body {
        let Statement::VariableDeclaration(list) = st else {
            continue;
        };
        if list.kind != VariableDeclarationKind::Var {
            continue;
        }
        let mut declared = Vec::new();
        for d in list.declarations.iter() {
            declared_names(&d.id, &mut declared);
        }
        let end = oxc_span::GetSpan::span(st).end;
        if !declared
            .iter()
            .any(|n| !functions.contains(n) && v.first.get(n).is_some_and(|at| *at < end))
        {
            continue;
        }
        mark(&**list as *const VariableDeclaration<'static> as usize);
        for n in declared {
            if !functions.contains(&n) && !names.contains(&n) {
                names.push(n);
            }
        }
    }
    names
}

/// The names a block declares from its start: functions, classes and every variable of its own statements.
pub fn hoisted(list: &[Stmt]) -> Vec<String> {
    let mut out = Vec::new();
    for s in list {
        match s {
            Statement::FunctionDeclaration(f) => {
                if let Some(i) = &f.id {
                    out.push(i.name.to_string());
                }
            }
            Statement::ClassDeclaration(c) => {
                if let Some(i) = &c.id {
                    out.push(i.name.to_string());
                }
            }
            Statement::VariableDeclaration(v) => {
                for d in v.declarations.iter() {
                    declared_names(&d.id, &mut out);
                }
            }
            _ => {}
        }
    }
    out
}

/// Every identifier text inside an expression: references, bindings and property names alike.
pub fn identifiers_in(e: &Ex, out: &mut HashSet<String>) {
    struct V<'o>(&'o mut HashSet<String>);
    impl<'a, 'o> Visit<'a> for V<'o> {
        fn visit_identifier_reference(&mut self, it: &IdentifierReference<'a>) {
            self.0.insert(it.name.to_string());
        }
        fn visit_binding_identifier(&mut self, it: &BindingIdentifier<'a>) {
            self.0.insert(it.name.to_string());
        }
        fn visit_identifier_name(&mut self, it: &IdentifierName<'a>) {
            self.0.insert(it.name.to_string());
        }
    }
    V(out).visit_expression(e);
}

/// Whether a call or `new` hands the class itself to something, as a registration does:
/// `Registry.provide(Self)`.
pub fn hands_over(e: &Ex, name: &str) -> bool {
    struct V<'n> {
        name: &'n str,
        found: bool,
    }
    impl<'a, 'n> Visit<'a> for V<'n> {
        fn visit_call_expression(&mut self, it: &CallExpression<'a>) {
            if it.arguments.iter().any(|a| self.is_self(a)) {
                self.found = true;
            }
            walk::walk_call_expression(self, it);
        }
        fn visit_new_expression(&mut self, it: &NewExpression<'a>) {
            if it.arguments.iter().any(|a| self.is_self(a)) {
                self.found = true;
            }
            walk::walk_new_expression(self, it);
        }
        fn visit_function(&mut self, _: &Function<'a>, _: ScopeFlags) {}
        fn visit_arrow_function_expression(&mut self, _: &ArrowFunctionExpression<'a>) {}
    }
    impl<'n> V<'n> {
        fn is_self(&self, a: &Argument<'_>) -> bool {
            match a {
                Argument::Identifier(i) => i.name == self.name,
                Argument::ThisExpression(_) => true,
                _ => false,
            }
        }
    }
    if matches!(
        e,
        Expression::FunctionExpression(_) | Expression::ArrowFunctionExpression(_)
    ) {
        return false;
    }
    let mut v = V { name, found: false };
    v.visit_expression(e);
    v.found
}
