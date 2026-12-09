//! Statements, functions, classes and module-level declarations.

use oxc_ast::ast::*;
use oxc_span::{GetSpan, Span};
use serde_json::{json, Map, Value};
use std::collections::HashSet;

use super::ctx::{pushed, scope, scope_of, undef, Packed, Scope, Scopes, Translator};
use super::expr::{kind_of, named, with};
use super::json::number;
use super::store::{Decl, DeclKind, Stmt};
use super::walks::{hoisted, nested_vars, param_names, read_before, reads_arguments, FnNode};

/// The variable a derived class's constructor holds its `this` in (the runtime names it too).
const DERIVED_THIS: &str = "this%";

/// `this` read as that variable, up to the functions that have a `this` of their own.
fn this_as_variable(v: Value) -> Value {
    match v {
        Value::Array(a) => Value::Array(a.into_iter().map(this_as_variable).collect()),
        Value::Object(o) => {
            if o.get("k").and_then(Value::as_str) == Some("this") {
                return json!({"k": "var", "n": DERIVED_THIS});
            }
            let is_fn = o.get("params").is_some_and(Value::is_array)
                && o.get("body").is_some_and(Value::is_array)
                && o.get("arrow").is_none_or(|a| a.as_bool() != Some(true));
            if o.get("k").and_then(Value::as_str) == Some("class") || is_fn {
                return Value::Object(o);
            }
            Value::Object(o.into_iter().map(|(k, x)| (k, this_as_variable(x))).collect())
        }
        other => other,
    }
}

/// Where the text of a node starts, past the modifiers that belong to what it sits in: `export`, `default`,
/// `static`, accessibility, `readonly`, `override`, `declare`, `abstract`.
pub fn text_start(text: &str, from: u32) -> u32 {
    const STRIP: [&str; 10] = [
        "export",
        "default",
        "static",
        "public",
        "private",
        "protected",
        "readonly",
        "override",
        "declare",
        "abstract",
    ];
    let bytes = text.as_bytes();
    let mut at = from as usize;
    loop {
        let mut i = at;
        loop {
            while i < bytes.len() && (bytes[i] as char).is_whitespace() {
                i += 1;
            }
            if text[i..].starts_with("//") {
                while i < bytes.len() && bytes[i] != b'\n' {
                    i += 1;
                }
            } else if text[i..].starts_with("/*") {
                i = text[i..].find("*/").map_or(bytes.len(), |p| i + p + 2);
            } else {
                break;
            }
        }
        let word_end = text[i..]
            .find(|c: char| !(c.is_alphanumeric() || c == '_' || c == '$'))
            .map_or(text.len(), |p| i + p);
        let word = &text[i..word_end];
        if STRIP.contains(&word) {
            let mut j = word_end;
            while j < bytes.len() && (bytes[j] as char).is_whitespace() {
                j += 1;
            }
            let next = text[j..].chars().next();
            if j > word_end
                && !matches!(
                    next,
                    Some('(' | '=' | ';' | ':' | ',' | '}' | '?' | '!' | '<' | ')') | None
                )
            {
                at = j;
                continue;
            }
        }
        return i as u32;
    }
}

impl Translator {
    // ---- functions ----------------------------------------------------------------------------------------

    /// A function as the program holds it, with where its text is.
    pub fn fn_(&mut self, n: FnNode, outer: &Scopes, arrow: bool, span: Span) -> Value {
        let f = self.fn_of(n, outer, arrow, false);
        let start = text_start(self.cur.text, span.start);
        let src = self.src_of(start, span.end);
        with(f, "src", src)
    }

    pub fn fn_with_start(&mut self, n: FnNode, outer: &Scopes, arrow: bool, start: u32, end: u32) -> Value {
        let f = self.fn_of(n, outer, arrow, false);
        let src = self.src_of(start, end);
        with(f, "src", src)
    }

    fn params(&mut self, params: &'static FormalParameters<'static>, l: &Scopes, scope: &Scope) -> Vec<Value> {
        let mut out = Vec::new();
        for p in params.items.iter() {
            let pat = self.pattern(&p.pattern, l, Some(scope));
            let mut m = Map::new();
            m.insert("pat".into(), pat);
            if let Some(d) = &p.initializer {
                m.insert("def".into(), self.expr(d, l));
            }
            m.insert("rest".into(), json!(false));
            out.push(Value::Object(m));
        }
        if let Some(r) = &params.rest {
            let pat = self.pattern(&r.rest.argument, l, Some(scope));
            out.push(json!({"pat": pat, "rest": true}));
        }
        out
    }

    fn fn_of(&mut self, n: FnNode, outer: &Scopes, arrow: bool, stripped: bool) -> Value {
        let saved = self.aliases.clone();
        let v = self.fn_body(n, outer, arrow, stripped);
        self.aliases = saved;
        v
    }

    fn fn_body(&mut self, n: FnNode, outer: &Scopes, arrow: bool, stripped: bool) -> Value {
        let scope = scope_of(&["arguments"]);
        let l = pushed(outer, &scope);
        for name in param_names(n.params()) {
            if name != "this" {
                self.aliases.remove(&name);
                scope.borrow_mut().insert(name);
            }
        }
        let params = self.params(n.params(), &l, &scope);
        if !stripped && (n.is_async() || n.is_generator()) {
            let mut f = self.fn_of(n, outer, arrow, true);
            if n.is_async() {
                f = with(f, "async", json!(true));
            }
            if n.is_generator() {
                f = with(f, "gen", json!(true));
            }
            return f;
        }
        let mut m = Map::new();
        m.insert("params".into(), Value::Array(params));
        let (directives, statements, expr_body): (
            &'static [Directive<'static>],
            &'static [Stmt],
            Option<&'static Expression<'static>>,
        ) = match n {
            FnNode::Func(f) => match &f.body {
                None => {
                    m.insert("body".into(), json!([]));
                    return Value::Object(m);
                }
                Some(b) => (&b.directives, &b.statements, None),
            },
            FnNode::Arrow(a) => match &a.body {
                ArrowFunctionBody::FunctionBody(b) => (&b.directives, &b.statements, None),
                other => (&[], &[], other.as_expression()),
            },
        };
        let args = !arrow && reads_arguments(n);
        if let Some(e) = expr_body {
            let v = self.expr(e, &l);
            m.insert("body".into(), json!([{"k": "ret", "v": v}]));
            m.insert("arrow".into(), json!(arrow));
            if args {
                m.insert("args".into(), json!(true));
            }
            return Value::Object(m);
        }
        // A `var` inside a block, a loop or a `catch` belongs to the whole function: declared at its top, and
        // assigned where it is written. A default that reads a name the body declares reads the one outside: the
        // body's declarations are in a scope of their own when it does.
        let separate = self.separate_body(n, statements);
        let own: Scope = if separate { super::ctx::scope() } else { scope.clone() };
        let inner = if separate { pushed(&l, &own) } else { l.clone() };
        let mut vars: Vec<String> = Vec::new();
        {
            let moved = &mut self.moved_vars;
            let mut mark = |p: usize| {
                moved.insert(p);
            };
            for v in nested_vars(statements, &mut mark) {
                if !vars.contains(&v) {
                    vars.push(v);
                }
            }
            for v in read_before(statements, &mut mark) {
                if !vars.contains(&v) {
                    vars.push(v);
                }
            }
        }
        vars.retain(|name| !scope.borrow().contains(name) && !own.borrow().contains(name));
        for name in &vars {
            own.borrow_mut().insert(name.clone());
        }
        let mut body: Vec<Value> = vars
            .iter()
            .map(|name| json!({"k": "let", "pat": {"k": "id", "n": name}, "v": {"k": "undef"}}))
            .collect();
        body.extend(self.directive_stmts(directives));
        body.extend(self.block(statements, &inner, Some(&own)));
        // `var a;` naming a parameter declares nothing new: `a` keeps the argument.
        let param_set: HashSet<String> = param_names(n.params()).into_iter().collect();
        body.retain(|st| {
            !(kind_of(st) == "let"
                && st["pat"]["k"] == "id"
                && st["v"]["k"] == "undef"
                && param_set.contains(st["pat"]["n"].as_str().unwrap_or("")))
        });
        m.insert(
            "body".into(),
            if separate {
                json!([{"k": "block", "body": body}])
            } else {
                Value::Array(body)
            },
        );
        m.insert("arrow".into(), json!(arrow));
        if args {
            m.insert("args".into(), json!(true));
        }
        Value::Object(m)
    }

    fn directive_stmts(&mut self, directives: &'static [Directive<'static>]) -> Vec<Value> {
        directives
            .iter()
            .map(|d| {
                let v = self.string_lit(&d.expression.value, d.expression.lone_surrogates, d.expression.span);
                json!({"k": "expr", "v": v})
            })
            .collect()
    }

    /// Whether a function's body must have a scope of its own: a parameter's default reads a name the body declares.
    fn separate_body(&mut self, n: FnNode, statements: &'static [Stmt]) -> bool {
        let params = n.params();
        let with_default: Vec<_> = params.items.iter().filter(|p| p.initializer.is_some()).collect();
        if with_default.is_empty() {
            return false;
        }
        let mut read: HashSet<String> = HashSet::new();
        for p in with_default {
            if let Some(i) = &p.initializer {
                super::walks::identifiers_in(i, &mut read);
            }
        }
        let pnames: HashSet<String> = param_names(params).into_iter().collect();
        let mut declared: HashSet<String> = HashSet::new();
        {
            let moved = &mut self.moved_vars;
            let mut mark = |p: usize| {
                moved.insert(p);
            };
            for v in nested_vars(statements, &mut mark) {
                declared.insert(v);
            }
        }
        for v in hoisted(statements) {
            declared.insert(v);
        }
        declared
            .iter()
            .any(|name| read.contains(name) && !pnames.contains(name))
    }

    // ---- statements ---------------------------------------------------------------------------------------

    pub fn block(&mut self, list: &'static [Stmt], l: &Scopes, scope_arg: Option<&Scope>) -> Vec<Value> {
        let own: Scope = match scope_arg {
            Some(s) => s.clone(),
            None => scope(),
        };
        let inner = if scope_arg.is_some() {
            l.clone()
        } else {
            pushed(l, &own)
        };
        for name in hoisted(list) {
            own.borrow_mut().insert(name);
        }
        list.iter().flat_map(|s| self.stmt(s, &inner, &own)).collect()
    }

    fn sub(&mut self, s: &'static Stmt, l: &Scopes) -> Vec<Value> {
        match s {
            Statement::BlockStatement(b) => self.block(&b.body, l, None),
            other => {
                let fresh = scope();
                let ls = pushed(l, &fresh);
                self.stmt(other, &ls, &fresh)
            }
        }
    }

    pub fn stmt(&mut self, s: &'static Stmt, l: &Scopes, scope_: &Scope) -> Vec<Value> {
        match s {
            Statement::VariableDeclaration(v) => self.decls(v, l, scope_),
            Statement::ReturnStatement(r) => {
                let v = match &r.argument {
                    Some(a) => self.expr(a, l),
                    None => undef(),
                };
                vec![json!({"k": "ret", "v": v})]
            }
            Statement::ExpressionStatement(e) => {
                let v = self.expr(&e.expression, l);
                vec![json!({"k": "expr", "v": v})]
            }
            Statement::IfStatement(i) => {
                self.probe = true;
                let c = self.expr(&i.test, l);
                let t = self.sub(&i.consequent, l);
                let e = match &i.alternate {
                    Some(a) => self.sub(a, l),
                    None => Vec::new(),
                };
                vec![json!({"k": "if", "c": c, "t": t, "e": e})]
            }
            Statement::BlockStatement(b) => {
                let body = self.block(&b.body, l, None);
                vec![json!({"k": "block", "body": body})]
            }
            Statement::ForOfStatement(f) => {
                let scope2 = scope();
                let l2 = pushed(l, &scope2);
                let pat = self.for_head(&f.left, l, &l2, &scope2);
                let of = self.expr(&f.right, l);
                let body = self.sub(&f.body, &l2);
                let mut m = Map::new();
                m.insert("k".into(), json!("for-of"));
                m.insert("pat".into(), pat);
                m.insert("of".into(), of);
                m.insert("body".into(), Value::Array(body));
                if f.r#await {
                    m.insert("await".into(), json!(true));
                }
                vec![Value::Object(m)]
            }
            Statement::ForInStatement(f) => {
                let scope2 = scope();
                let l2 = pushed(l, &scope2);
                let pat = self.for_head(&f.left, l, &l2, &scope2);
                let of = self.expr(&f.right, l);
                let body = self.sub(&f.body, &l2);
                vec![json!({"k": "for-in", "pat": pat, "of": of, "body": body})]
            }
            Statement::ForStatement(f) => {
                let scope2 = scope();
                let l2 = pushed(l, &scope2);
                let init: Vec<Value> = match &f.init {
                    None => Vec::new(),
                    Some(ForStatementInit::VariableDeclaration(v)) => self.decls(v, &l2, &scope2),
                    Some(other) => {
                        let v = self.expr(other.to_expression(), &l2);
                        vec![json!({"k": "expr", "v": v})]
                    }
                };
                let c = match &f.test {
                    Some(t) => self.expr(t, &l2),
                    None => json!({"k": "lit", "v": true}),
                };
                let step = match &f.update {
                    Some(u) => self.expr(u, &l2),
                    None => undef(),
                };
                let body = self.sub(&f.body, &l2);
                vec![json!({"k": "for", "init": init, "c": c, "step": step, "body": body})]
            }
            Statement::WhileStatement(w) => {
                self.probe = true;
                let c = self.expr(&w.test, l);
                let body = self.sub(&w.body, l);
                vec![json!({"k": "while", "c": c, "body": body})]
            }
            Statement::DoWhileStatement(w) => {
                self.probe = true;
                let c = self.expr(&w.test, l);
                let body = self.sub(&w.body, l);
                vec![json!({"k": "do", "c": c, "body": body})]
            }
            Statement::BreakStatement(b) => {
                let mut m = Map::new();
                m.insert("k".into(), json!("break"));
                if let Some(x) = &b.label {
                    m.insert("label".into(), json!(x.name.as_str()));
                }
                vec![Value::Object(m)]
            }
            Statement::ContinueStatement(b) => {
                let mut m = Map::new();
                m.insert("k".into(), json!("continue"));
                if let Some(x) = &b.label {
                    m.insert("label".into(), json!(x.name.as_str()));
                }
                vec![Value::Object(m)]
            }
            Statement::ThrowStatement(t) => {
                let v = self.expr(&t.argument, l);
                vec![json!({"k": "throw", "v": v})]
            }
            Statement::TryStatement(t) => {
                let scope2 = scope();
                let l2 = pushed(l, &scope2);
                let param = t
                    .handler
                    .as_ref()
                    .and_then(|h| h.param.as_ref())
                    .map(|p| self.pattern(&p.pattern, &l2, Some(&scope2)));
                let body = self.block(&t.block.body, l, None);
                let handler = t.handler.as_ref().map(|h| self.block(&h.body.body, &l2, None));
                let fin = t.finalizer.as_ref().map(|f| self.block(&f.body, l, None));
                let mut m = Map::new();
                m.insert("k".into(), json!("try"));
                m.insert("body".into(), Value::Array(body));
                if let Some(p) = param {
                    m.insert("param".into(), p);
                }
                if let Some(h) = handler {
                    m.insert("handler".into(), Value::Array(h));
                }
                if let Some(f) = fin {
                    m.insert("fin".into(), Value::Array(f));
                }
                vec![Value::Object(m)]
            }
            Statement::SwitchStatement(sw) => {
                let scope2 = scope();
                let l2 = pushed(l, &scope2);
                let v = self.expr(&sw.discriminant, l);
                let cases: Vec<Value> = sw
                    .cases
                    .iter()
                    .map(|c| {
                        let test = match &c.test {
                            Some(t) => self.expr(t, &l2),
                            None => Value::Null,
                        };
                        let body: Vec<Value> = c.consequent.iter().flat_map(|x| self.stmt(x, &l2, &scope2)).collect();
                        json!({"test": test, "body": body})
                    })
                    .collect();
                vec![json!({"k": "switch", "v": v, "cases": cases})]
            }
            Statement::LabeledStatement(lb) => {
                if lb.label.name == "yield" {
                    self.problem(lb.label.span, "yield used as a label in strict code");
                }
                let body = self.stmt(&lb.body, l, scope_);
                vec![json!({"k": "label", "label": lb.label.name.as_str(), "body": body})]
            }
            Statement::FunctionDeclaration(f) if f.id.is_some() => {
                let name = f.id.as_ref().map(|i| i.name.to_string()).unwrap_or_default();
                let fnv = with(self.fn_(FnNode::Func(f), l, false, f.span), "name", json!(name));
                vec![json!({"k": "let", "pat": {"k": "id", "n": name}, "v": {"k": "fn", "fn": fnv}})]
            }
            Statement::ClassDeclaration(c) if c.id.is_some() => {
                let name = c.id.as_ref().map(|i| i.name.to_string()).unwrap_or_default();
                let cl = with(with(self.cls(c, l), "selfName", json!(name)), "name", json!(name));
                vec![json!({"k": "let", "pat": {"k": "id", "n": name}, "v": {"k": "class", "cls": cl}})]
            }
            Statement::EmptyStatement(_)
            | Statement::TSTypeAliasDeclaration(_)
            | Statement::TSInterfaceDeclaration(_) => Vec::new(),
            other => {
                let span = other.span();
                let what = format!("unsupported statement {}", statement_kind(other));
                self.problem(span, &what);
                Vec::new()
            }
        }
    }

    /// The head of a `for … of` or `for … in`: a declaration's pattern, or the places a bare pattern assigns.
    fn for_head(&mut self, left: &'static ForStatementLeft<'static>, l: &Scopes, l2: &Scopes, scope2: &Scope) -> Value {
        match left {
            ForStatementLeft::VariableDeclaration(v) => {
                let id = &v.declarations[0].id;
                if self
                    .moved_vars
                    .contains(&(&**v as *const VariableDeclaration<'static> as usize))
                {
                    let p = self.pattern(id, l2, None);
                    targets(p)
                } else {
                    self.pattern(id, l2, Some(scope2))
                }
            }
            other => {
                let t = other.to_assignment_target();
                let p = self.assign_pattern(t, l);
                targets(p)
            }
        }
    }

    fn decls(&mut self, list: &'static VariableDeclaration<'static>, l: &Scopes, scope_: &Scope) -> Vec<Value> {
        let moved = self
            .moved_vars
            .contains(&(list as *const VariableDeclaration<'static> as usize));
        let mut out = Vec::new();
        for d in list.declarations.iter() {
            let name = match &d.id {
                BindingPattern::BindingIdentifier(i) => Some(i.name.as_str()),
                _ => None,
            };
            if moved {
                let Some(init) = &d.init else { continue };
                let t = match name {
                    Some(n) => json!({"k": "var", "n": n}),
                    None => {
                        let p = self.pattern(&d.id, l, None);
                        json!({"k": "pattern", "pat": targets(p)})
                    }
                };
                self.probe = true;
                let v = self.expr(init, l);
                let v = named(v, name);
                out.push(json!({"k": "expr", "v": {"k": "assign", "op": "=", "t": t, "v": v}}));
            } else {
                let pat = self.pattern(&d.id, l, Some(scope_));
                let v = match &d.init {
                    Some(init) => {
                        // A built-in kept in a variable is tested later, as a polyfill does.
                        let path = self.global_path(init, l);
                        self.probe = true;
                        let v = self.expr(init, l);
                        if let Some(n) = name {
                            match path {
                                Some(p) => self.aliases.insert(n.to_string(), p),
                                None => self.aliases.remove(n),
                            };
                        }
                        named(v, name)
                    }
                    None => {
                        if let Some(n) = name {
                            self.aliases.remove(n);
                        }
                        undef()
                    }
                };
                out.push(json!({"k": "let", "pat": pat, "v": v}));
            }
        }
        out
    }

    // ---- classes ------------------------------------------------------------------------------------------

    pub fn cls(&mut self, c: &'static Class<'static>, l: &Scopes) -> Value {
        let mut m = Map::new();
        m.insert("fields".into(), json!([]));
        m.insert("methods".into(), json!({}));
        m.insert("getters".into(), json!({}));
        m.insert("statics".into(), json!({}));
        m.insert("staticGetters".into(), json!({}));
        m.insert("staticFields".into(), json!([]));
        let derived = c.heritage.is_some();
        if let Some(h) = &c.heritage {
            m.insert("ext".into(), self.expr(&h.expression, l));
        }
        let file = self.cur;
        let opts = self.options_for(&file.path).clone();
        let is_ts_source = matches!(
            file.lang,
            super::source::Language::TypeScript | super::source::Language::Tsx
        ) && !file.is_declaration;
        if is_ts_source && !opts.define_class_fields() {
            m.insert("assign".into(), json!(true));
        }
        let mut dec_instance: Vec<Value> = Vec::new();
        let mut dec_static: Vec<Value> = Vec::new();
        if !c.decorators.is_empty() {
            if !opts.experimental_decorators {
                self.problem(c.span, "standard (non-experimental) decorator");
            } else {
                let ds: Vec<Value> = c.decorators.iter().map(|d| self.expr(&d.expression, l)).collect();
                m.insert("decorators".into(), Value::Array(ds));
            }
        }
        for member in c.body.body.iter() {
            self.class_member(
                &mut m,
                member,
                l,
                derived,
                &opts.experimental_decorators,
                &mut dec_instance,
                &mut dec_static,
            );
        }
        if !dec_instance.is_empty() || !dec_static.is_empty() {
            dec_instance.extend(dec_static);
            m.insert("memberDecorators".into(), Value::Array(dec_instance));
        }
        let mods = c
            .decorators
            .last()
            .map_or(c.span.start, |d| d.span.end.max(c.span.start));
        let start = text_start(self.cur.text, mods.max(c.span.start));
        let src = self.src_of(start, c.span.end);
        m.insert("src".into(), src);
        Value::Object(m)
    }

    #[allow(clippy::too_many_arguments)]
    fn class_member(
        &mut self,
        m: &mut Map<String, Value>,
        member: &'static ClassElement<'static>,
        l: &Scopes,
        derived: bool,
        experimental: &bool,
        dec_instance: &mut Vec<Value>,
        dec_static: &mut Vec<Value>,
    ) {
        // The parts of a member that every kind has.
        let (key, computed, is_static, decorators, span): (
            Option<&'static PropertyKey<'static>>,
            bool,
            bool,
            &'static [Decorator<'static>],
            Span,
        ) = match member {
            ClassElement::MethodDefinition(x) => (Some(&x.key), x.computed, x.r#static, &x.decorators, x.span),
            ClassElement::PropertyDefinition(x) => (Some(&x.key), x.computed, x.r#static, &x.decorators, x.span),
            ClassElement::AccessorProperty(x) => (Some(&x.key), x.computed, x.r#static, &x.decorators, x.span),
            ClassElement::StaticBlock(x) => (None, false, true, &[], x.span),
            ClassElement::TSIndexSignature(_) => return,
        };
        let symbol: Option<String> = match key {
            Some(k) if computed => match k.as_expression() {
                Some(Expression::StaticMemberExpression(sm)) => match &sm.object {
                    Expression::Identifier(i) if i.name == "Symbol" => Some(format!("@@Symbol.{}", sm.property.name)),
                    _ => None,
                },
                _ => None,
            },
            _ => None,
        };
        let literal_key = |k: &PropertyKey<'_>| -> Option<String> {
            match k.as_expression()? {
                Expression::StringLiteral(s) => Some(s.value.to_string()),
                Expression::TemplateLiteral(t) if t.expressions.is_empty() => {
                    t.quasis[0].value.cooked.as_ref().map(|c| c.to_string())
                }
                Expression::NumericLiteral(n) => Some(number(n.value)),
                _ => None,
            }
        };
        let computed_key: Option<&'static Expression<'static>> = match key {
            Some(k) if computed && symbol.is_none() && literal_key(k).is_none() => k.as_expression(),
            _ => None,
        };
        let name: String = match (&symbol, key) {
            (Some(s), _) => s.clone(),
            (None, Some(k)) => match k {
                PropertyKey::StaticIdentifier(i) => i.name.to_string(),
                PropertyKey::PrivateIdentifier(i) => format!("#{}", i.name),
                PropertyKey::StringLiteral(s) => s.value.to_string(),
                PropertyKey::NumericLiteral(n) => number(n.value),
                other if computed => literal_key(other).unwrap_or_else(|| {
                    let s = other.span();
                    format!("[{}]", &self.cur.text[s.start as usize..s.end as usize])
                }),
                other => {
                    let s = other.span();
                    self.cur.text[s.start as usize..s.end as usize].to_string()
                }
            },
            (None, None) => String::new(),
        };
        // A method, getter or setter whose name is computed at run time.
        if let (Some(ck), ClassElement::MethodDefinition(md)) = (computed_key, member) {
            if matches!(
                md.kind,
                MethodDefinitionKind::Method | MethodDefinitionKind::Get | MethodDefinitionKind::Set
            ) {
                if md.value.body.is_none() {
                    return;
                }
                if !decorators.is_empty() {
                    self.problem(span, "decorator on a computed member name");
                }
                let kind = match md.kind {
                    MethodDefinitionKind::Method => "m",
                    MethodDefinitionKind::Get => "g",
                    _ => "s",
                };
                let key_v = self.expr(ck, l);
                let f = with(self.method_fn(md, l), "method", json!(true));
                let list = m.entry("computed").or_insert_with(|| json!([]));
                if let Value::Array(a) = list {
                    a.push(json!({"key": key_v, "kind": kind, "static": is_static, "f": f}));
                }
                return;
            }
        }
        let declare = matches!(member, ClassElement::PropertyDefinition(p) if p.declare);
        if computed_key.is_some()
            && matches!(
                member,
                ClassElement::PropertyDefinition(_) | ClassElement::AccessorProperty(_)
            )
            && !declare
        {
            self.problem(span, "class field with a computed name");
        }
        if !decorators.is_empty() {
            if !*experimental {
                self.problem(span, "standard (non-experimental) decorator");
            } else if computed {
                self.problem(span, "decorator on a computed member name");
            } else {
                let ds: Vec<Value> = decorators.iter().map(|d| self.expr(&d.expression, l)).collect();
                let is_prop = !matches!(member, ClassElement::MethodDefinition(_));
                let entry = json!({"n": name, "static": is_static, "desc": !is_prop, "ds": ds});
                if is_static {
                    dec_static.push(entry);
                } else {
                    dec_instance.push(entry);
                }
            }
        }
        match member {
            ClassElement::MethodDefinition(md) => match md.kind {
                MethodDefinitionKind::Constructor => {
                    let mut f = self.method_fn(md, l);
                    let assigns: Vec<Value> = md
                        .value
                        .params
                        .items
                        .iter()
                        .filter(|p| p.accessibility.is_some() || p.readonly)
                        .filter_map(|p| match &p.pattern {
                            BindingPattern::BindingIdentifier(i) => Some(i.name.to_string()),
                            _ => None,
                        })
                        .map(|n| {
                            json!({"k": "expr", "v": {"k": "assign", "op": "=",
                                "t": {"k": "get", "o": {"k": "this"}, "p": {"k": "lit", "v": n}},
                                "v": {"k": "var", "n": n}}})
                        })
                        .collect();
                    if let Some(Value::Array(body)) = f.get_mut("body") {
                        let at = body
                            .iter()
                            .position(|s| kind_of(s) == "expr" && kind_of(&s["v"]) == "super-call")
                            .map_or(0, |i| i + 1);
                        for (i, a) in assigns.into_iter().enumerate() {
                            body.insert(at + i, a);
                        }
                        if derived {
                            let taken = std::mem::take(body);
                            let mut nb =
                                vec![json!({"k": "let", "pat": {"k": "id", "n": DERIVED_THIS}, "v": {"k": "this"}})];
                            if let Value::Array(items) = this_as_variable(Value::Array(taken)) {
                                nb.extend(items);
                            }
                            *body = nb;
                        }
                    }
                    m.insert("ctor".into(), f);
                }
                MethodDefinitionKind::Method => {
                    if md.value.body.is_none() {
                        return;
                    }
                    let f = with(with(self.method_fn(md, l), "name", json!(name)), "method", json!(true));
                    let table = if is_static { "statics" } else { "methods" };
                    if let Some(Value::Object(t)) = m.get_mut(table) {
                        t.insert(name, f);
                    }
                }
                MethodDefinitionKind::Get => {
                    let f = with(self.method_fn(md, l), "method", json!(true));
                    let table = if is_static { "staticGetters" } else { "getters" };
                    if let Some(Value::Object(t)) = m.get_mut(table) {
                        t.insert(name, f);
                    }
                }
                MethodDefinitionKind::Set => {
                    if md.value.body.is_some() {
                        let f = with(self.method_fn(md, l), "method", json!(true));
                        let table = if is_static { "staticSetters" } else { "setters" };
                        let t = m.entry(table).or_insert_with(|| json!({}));
                        if let Value::Object(t) = t {
                            t.insert(name, f);
                        }
                    }
                }
            },
            ClassElement::PropertyDefinition(p) => {
                if p.declare {
                    return;
                }
                let v = p.value.as_ref().map(|v| self.expr(v, l));
                self.push_field(m, is_static, name, v);
            }
            ClassElement::AccessorProperty(p) => {
                let v = p.value.as_ref().map(|v| self.expr(v, l));
                self.push_field(m, is_static, name, v);
            }
            ClassElement::StaticBlock(b) => {
                let body = self.block(&b.body, l, None);
                if let Some(Value::Array(a)) = m.get_mut("staticFields") {
                    a.push(json!({"n": "", "block": body}));
                }
            }
            ClassElement::TSIndexSignature(_) => {}
        }
    }

    fn push_field(&mut self, m: &mut Map<String, Value>, is_static: bool, name: String, v: Option<Value>) {
        let mut f = Map::new();
        f.insert("n".into(), json!(name));
        if let Some(v) = v {
            f.insert("v".into(), v);
        }
        let list = if is_static { "staticFields" } else { "fields" };
        if let Some(Value::Array(a)) = m.get_mut(list) {
            a.push(Value::Object(f));
        }
    }

    fn method_fn(&mut self, md: &'static MethodDefinition<'static>, l: &Scopes) -> Value {
        let after = md
            .decorators
            .last()
            .map_or(md.span.start, |d| d.span.end.max(md.span.start));
        let start = text_start(self.cur.text, after);
        self.fn_with_start(FnNode::Func(&md.value), l, false, start, md.span.end)
    }

    // ---- module-level declarations ------------------------------------------------------------------------

    /// Translates one declaration into its global.
    pub fn top(&mut self, id: &str, decl: Decl) {
        let file = self.store.get(decl.file);
        let saved = self.cur;
        self.cur = file;
        let none: Scopes = Vec::new();
        let g: Value = match decl.kind {
            DeclKind::Function(f) => {
                let name = f.id.as_ref().map_or("default".to_string(), |i| i.name.to_string());
                let after = f.span.start;
                let start = text_start(file.text, after);
                let fnv = self.fn_with_start(FnNode::Func(f), &none, false, start, f.span.end);
                json!({"fn": with(fnv, "name", json!(name))})
            }
            DeclKind::Class(c) => json!({"cls": self.cls(c, &none)}),
            DeclKind::Var(d, kind) => {
                let name = match &d.id {
                    BindingPattern::BindingIdentifier(i) => Some(i.name.as_str()),
                    _ => None,
                };
                let init = match &d.init {
                    Some(i) => {
                        self.probe = true;
                        let v = self.expr(i, &none);
                        named(v, name)
                    }
                    None => undef(),
                };
                let mut m = Map::new();
                m.insert("init".into(), init);
                if kind == VariableDeclarationKind::Var {
                    m.insert("var".into(), json!(true));
                }
                Value::Object(m)
            }
            DeclKind::Binding { root, name } => {
                let sc = scope();
                let ls = vec![sc.clone()];
                let pat = self.pattern(&root.id, &ls, Some(&sc));
                let root_decl = self.root_decl(decl.file, root);
                let r = self.id_of(root_decl);
                json!({"init": {"k": "call",
                    "f": {"k": "fn", "fn": {"params": [{"pat": pat}], "body": [{"k": "ret", "v": {"k": "var", "n": name}}], "arrow": true}},
                    "a": [{"k": "ref", "id": r}]}})
            }
            DeclKind::ExportAssign(e) => json!({"init": self.expr(e, &none)}),
            DeclKind::Enum(e) => {
                let mut next = 0f64;
                let props: Vec<Value> = e
                    .body
                    .members
                    .iter()
                    .map(|m| {
                        let v = match &m.initializer {
                            Some(init) => {
                                let v = self.expr(init, &none);
                                if let Expression::NumericLiteral(n) = init {
                                    next = n.value + 1.0;
                                }
                                v
                            }
                            None => {
                                let v = self.lit_num(next);
                                next += 1.0;
                                v
                            }
                        };
                        let name = match &m.id {
                            TSEnumMemberName::Identifier(i) => i.name.to_string(),
                            TSEnumMemberName::String(s) => s.value.to_string(),
                            TSEnumMemberName::ComputedString(s) => s.value.to_string(),
                            TSEnumMemberName::ComputedTemplateString(t) => t.quasis[0]
                                .value
                                .cooked
                                .as_ref()
                                .map_or(String::new(), |c| c.to_string()),
                        };
                        json!({"k": "prop", "key": {"k": "lit", "v": name}, "v": v})
                    })
                    .collect();
                json!({"init": {"k": "obj", "props": props}})
            }
            DeclKind::Other(_) => {
                self.problem(Span::new(decl.start, decl.start), "unsupported module declaration");
                json!({})
            }
        };
        self.out.globals.insert(id.to_string(), Packed::new(&g));
        self.cur = saved;
    }

    /// The declaration of the declarator a destructured name belongs to.
    fn root_decl(&self, file: usize, root: &'static VariableDeclarator<'static>) -> Decl {
        let f = self.store.get(file);
        for item in f.items.iter() {
            if let super::store::ItemKind::Var { decls, .. } = &item.kind {
                for v in decls {
                    if let DeclKind::Var(d, _) = v.decl.kind {
                        if std::ptr::eq(d, root) {
                            return v.decl;
                        }
                    }
                }
            }
        }
        Decl {
            file,
            kind: DeclKind::Var(root, VariableDeclarationKind::Const),
            start: root.id.span().start,
            ambient: false,
        }
    }
}

/// A declaring pattern as an assigning one: each name it declares becomes the variable of that name.
fn targets(p: Value) -> Value {
    match kind_of(&p) {
        "id" => json!({"k": "target", "t": {"k": "var", "n": p["n"]}}),
        "obj" | "arr" => {
            let mut m = match p {
                Value::Object(m) => m,
                other => return other,
            };
            let is_obj = m.get("k").and_then(Value::as_str) == Some("obj");
            if is_obj {
                if let Some(Value::Array(props)) = m.get_mut("props") {
                    for x in props.iter_mut() {
                        if let Some(pat) = x.get_mut("pat") {
                            *pat = targets(pat.take());
                        }
                    }
                }
            } else if let Some(Value::Array(items)) = m.get_mut("items") {
                for x in items.iter_mut() {
                    if let Some(pat) = x.get_mut("pat") {
                        *pat = targets(pat.take());
                    }
                }
            }
            // A rest name becomes a place too: `{ rp }` in place of the declared `rest`.
            if let Some(Value::String(r)) = m.shift_remove("rest") {
                m.insert("rp".into(), targets(json!({"k": "id", "n": r})));
            } else if let Some(rp) = m.get_mut("rp") {
                *rp = targets(rp.take());
            }
            Value::Object(m)
        }
        _ => p,
    }
}

fn statement_kind(s: &Statement<'_>) -> &'static str {
    match s {
        Statement::DebuggerStatement(_) => "DebuggerStatement",
        Statement::WithStatement(_) => "WithStatement",
        Statement::ImportDeclaration(_) => "ImportDeclaration",
        Statement::TSEnumDeclaration(_) => "EnumDeclaration",
        Statement::TSNamespaceDeclaration(_)
        | Statement::TSExternalModuleDeclaration(_)
        | Statement::TSGlobalDeclaration(_) => "ModuleDeclaration",
        Statement::ExportDefaultDeclaration(_) | Statement::TSExportAssignment(_) => "ExportAssignment",
        Statement::FunctionDeclaration(_) => "FunctionDeclaration",
        Statement::ClassDeclaration(_) => "ClassDeclaration",
        _ => "ExportDeclaration",
    }
}
