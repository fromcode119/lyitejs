//! Expressions, patterns, assignment targets and JSX.

use oxc_ast::ast::*;
use oxc_span::{GetSpan, Span};
use serde_json::{json, Map, Value};

use super::ctx::{has, undef, var, Scope, Scopes, Translator};
use super::json::number;
use super::store::Ex;
use super::walks::FnNode;

/// A key added to an object that has a place for it.
pub fn with(mut v: Value, key: &str, x: Value) -> Value {
    if let Value::Object(m) = &mut v {
        m.insert(key.to_string(), x);
    }
    v
}

pub fn kind_of(v: &Value) -> &str {
    v.get("k").and_then(Value::as_str).unwrap_or("")
}

impl Translator {
    pub fn expr(&mut self, e: &'static Ex, l: &Scopes) -> Value {
        // What the parent told about this expression is for an identifier or a member, or for what wraps one.
        if !matches!(
            e,
            Expression::Identifier(_)
                | Expression::StaticMemberExpression(_)
                | Expression::ComputedMemberExpression(_)
                | Expression::PrivateFieldExpression(_)
                | Expression::ChainExpression(_)
                | Expression::TSAsExpression(_)
                | Expression::TSSatisfiesExpression(_)
                | Expression::TSNonNullExpression(_)
                | Expression::TSTypeAssertion(_)
                | Expression::TSInstantiationExpression(_)
                | Expression::ParenthesizedExpression(_)
        ) {
            self.probe = false;
            self.used = None;
        }
        match e {
            Expression::TSAsExpression(x) => self.expr(&x.expression, l),
            Expression::TSSatisfiesExpression(x) => self.expr(&x.expression, l),
            Expression::TSNonNullExpression(x) => self.expr(&x.expression, l),
            Expression::TSTypeAssertion(x) => self.expr(&x.expression, l),
            Expression::TSInstantiationExpression(x) => self.expr(&x.expression, l),
            Expression::ParenthesizedExpression(x) => self.expr(&x.expression, l),
            Expression::StringLiteral(s) => self.string_lit(&s.value, s.lone_surrogates, s.span),
            Expression::NumericLiteral(n) => self.lit_num(n.value),
            Expression::BigIntLiteral(b) => json!({"k": "bigint", "v": b.value.as_str()}),
            Expression::BooleanLiteral(b) => self.lit(Value::Bool(b.value)),
            Expression::NullLiteral(_) => self.lit(Value::Null),
            Expression::ThisExpression(_) => json!({"k": "this"}),
            Expression::Super(_) => json!({"k": "super"}),
            Expression::Identifier(i) => {
                if i.name == "yield" {
                    return self.problem(i.span, "yield used as a name in strict code");
                }
                if i.name == "undefined" {
                    return undef();
                }
                self.resolve_ident(i.name.as_str(), i.span, l, false)
            }
            Expression::RegExpLiteral(r) => self.regex_literal(r),
            Expression::TemplateLiteral(t) => self.template(t, l),
            Expression::StaticMemberExpression(_)
            | Expression::ComputedMemberExpression(_)
            | Expression::PrivateFieldExpression(_) => self.spine(e, l, false).0,
            Expression::CallExpression(c) => self.call(c, l, false).0,
            Expression::ChainExpression(c) => match &c.expression {
                ChainElement::CallExpression(call) => self.call(call, l, true).0,
                ChainElement::TSNonNullExpression(n) => self.spine(&n.expression, l, true).0,
                other => self.member_in(other.to_member_expression(), l, true).0,
            },
            Expression::ImportExpression(i) => self.import_call(i, l),
            Expression::NewExpression(n) => {
                if matches!(
                    n.callee,
                    Expression::Identifier(_)
                        | Expression::StaticMemberExpression(_)
                        | Expression::ComputedMemberExpression(_)
                ) {
                    self.used = Some(n.span);
                }
                let f = self.expr(&n.callee, l);
                self.used = None;
                let a = self.args(&n.arguments, l);
                json!({"k": "new", "f": f, "a": a})
            }
            Expression::ConditionalExpression(c) => {
                self.probe = true;
                let t = self.expr(&c.test, l);
                let a = self.expr(&c.consequent, l);
                let b = self.expr(&c.alternate, l);
                json!({"k": "cond", "c": t, "t": a, "e": b})
            }
            Expression::UnaryExpression(u) => match u.operator {
                UnaryOperator::Delete => {
                    self.probe = true;
                    let t = self.target_expr(&u.argument, l);
                    json!({"k": "delete", "t": t})
                }
                UnaryOperator::Void => {
                    let a = self.expr(&u.argument, l);
                    json!({"k": "seq", "items": [a, undef()]})
                }
                UnaryOperator::Typeof => {
                    let a = match &u.argument {
                        Expression::Identifier(i) if i.name != "yield" && i.name != "undefined" => {
                            self.resolve_ident(i.name.as_str(), i.span, l, true)
                        }
                        other => {
                            self.probe = true;
                            self.expr(other, l)
                        }
                    };
                    json!({"k": "un", "op": "typeof", "a": a})
                }
                op => {
                    self.probe = op == UnaryOperator::LogicalNot;
                    let a = self.expr(&u.argument, l);
                    json!({"k": "un", "op": op.as_str(), "a": a})
                }
            },
            Expression::UpdateExpression(u) => {
                let t = self.simple_target(&u.argument, l);
                json!({"k": "update", "op": u.operator.as_str(), "prefix": u.prefix, "t": t})
            }
            Expression::AssignmentExpression(a) => {
                // A polyfill assigns the built-in it finds missing.
                self.probe = matches!(
                    a.operator,
                    AssignmentOperator::Assign | AssignmentOperator::LogicalOr | AssignmentOperator::LogicalNullish
                );
                let t = self.assign_target(&a.left, l);
                self.probe = false;
                let v = self.expr(&a.right, l);
                json!({"k": "assign", "op": a.operator.as_str(), "t": t, "v": v})
            }
            Expression::SequenceExpression(s) => {
                let mut acc = self.expr(&s.expressions[0], l);
                for x in s.expressions.iter().skip(1) {
                    let b = self.expr(x, l);
                    acc = json!({"k": "seq", "items": [acc, b]});
                }
                acc
            }
            Expression::LogicalExpression(x) => {
                let op = x.operator.as_str();
                if let Some(run) = logical_run(x) {
                    let items: Vec<Value> = run
                        .iter()
                        .enumerate()
                        .map(|(i, e)| {
                            self.probe = i == 0;
                            self.expr(e, l)
                        })
                        .collect();
                    return json!({"k": "chain", "op": op, "items": items});
                }
                self.probe = true;
                let a = self.expr(&x.left, l);
                let b = self.expr(&x.right, l);
                json!({"k": "logic", "op": op, "a": a, "b": b})
            }
            Expression::BinaryExpression(x) => {
                let op = x.operator.as_str();
                if let Some(run) = binary_run(x) {
                    let items: Vec<Value> = run.iter().map(|e| self.expr(e, l)).collect();
                    return json!({"k": "chain", "op": op, "items": items});
                }
                let tests = matches!(
                    x.operator,
                    BinaryOperator::Equality
                        | BinaryOperator::Inequality
                        | BinaryOperator::StrictEquality
                        | BinaryOperator::StrictInequality
                        | BinaryOperator::In
                );
                self.probe = tests;
                let a = self.expr(&x.left, l);
                self.probe = tests;
                let b = self.expr(&x.right, l);
                json!({"k": "bin", "op": op, "a": a, "b": b})
            }
            Expression::PrivateInExpression(x) => {
                let a = self.problem(x.left.span, "unsupported expression PrivateIdentifier");
                let b = self.expr(&x.right, l);
                json!({"k": "bin", "op": "in", "a": a, "b": b})
            }
            Expression::ArrayExpression(a) => {
                let items: Vec<Value> = a
                    .elements
                    .iter()
                    .map(|el| match el {
                        ArrayExpressionElement::SpreadElement(s) => {
                            let v = self.expr(&s.argument, l);
                            json!({"k": "spread", "v": v})
                        }
                        ArrayExpressionElement::Elision(_) => undef(),
                        other => self.expr(other.to_expression(), l),
                    })
                    .collect();
                json!({"k": "arr", "items": items})
            }
            Expression::ObjectExpression(o) => {
                let props: Vec<Value> = o.properties.iter().map(|p| self.obj_prop(p, l)).collect();
                json!({"k": "obj", "props": props})
            }
            Expression::FunctionExpression(f) => {
                if let Some(id) = &f.id {
                    if self.cur.parsed.self_named.contains(&f.span.start) {
                        let name = id.name.to_string();
                        let inner = super::ctx::scope_of(&[&name]);
                        let mut ls = l.clone();
                        ls.push(inner);
                        let fnv = with(self.fn_(FnNode::Func(f), &ls, false, f.span), "name", json!(name));
                        return json!({"k": "call", "f": {"k": "fn", "fn": {"params": [], "body": [
                            {"k": "let", "pat": {"k": "id", "n": name}, "v": {"k": "fn", "fn": fnv}},
                            {"k": "ret", "v": {"k": "var", "n": name}}
                        ], "arrow": true}}, "a": []});
                    }
                }
                let v = json!({"k": "fn", "fn": self.fn_(FnNode::Func(f), l, false, f.span)});
                named(v, f.id.as_ref().map(|i| i.name.as_str()))
            }
            Expression::ArrowFunctionExpression(a) => {
                json!({"k": "fn", "fn": self.fn_(FnNode::Arrow(a), l, true, a.span)})
            }
            Expression::TaggedTemplateExpression(t) => {
                if self.is_string_raw(&t.tag, l) {
                    let q = &t.quasi;
                    if q.expressions.is_empty() {
                        return self.lit_str(&raw_text(q.quasis[0].value.raw.as_str()));
                    }
                    let mut parts: Vec<Value> = vec![json!(raw_text(q.quasis[0].value.raw.as_str()))];
                    for (i, x) in q.expressions.iter().enumerate() {
                        parts.push(self.expr(x, l));
                        parts.push(json!(raw_text(q.quasis[i + 1].value.raw.as_str())));
                    }
                    return json!({"k": "tpl", "parts": parts});
                }
                self.tagged_template(t, l)
            }
            Expression::JSXElement(_) | Expression::JSXFragment(_) => self.jsx(e, l),
            Expression::ClassExpression(c) => {
                let Some(id) = &c.id else {
                    return json!({"k": "class", "cls": self.cls(c, l)});
                };
                let name = id.name.to_string();
                let inner = super::ctx::scope_of(&[&name]);
                let mut ls = l.clone();
                ls.push(inner);
                let mut cl = self.cls(c, &ls);
                cl = with(with(cl, "selfName", json!(name)), "name", json!(name));
                json!({"k": "call", "f": {"k": "fn", "fn": {"params": [], "body": [
                    {"k": "let", "pat": {"k": "id", "n": name}, "v": {"k": "class", "cls": cl}},
                    {"k": "ret", "v": {"k": "var", "n": name}}
                ], "arrow": true}}, "a": []})
            }
            Expression::AwaitExpression(a) => {
                let v = self.expr(&a.argument, l);
                json!({"k": "await", "v": v})
            }
            Expression::YieldExpression(y) => {
                let mut m = Map::new();
                m.insert("k".into(), json!("yield"));
                if let Some(a) = &y.argument {
                    m.insert("v".into(), self.expr(a, l));
                }
                if y.delegate {
                    m.insert("d".into(), json!(true));
                }
                Value::Object(m)
            }
            Expression::ImportMeta(m) => self.problem(m.span, "unsupported expression MetaProperty"),
            Expression::NewTarget(m) => self.problem(m.span, "unsupported expression MetaProperty"),
            other => {
                let span = other.span();
                self.problem(span, "unsupported expression")
            }
        }
    }

    pub fn string_lit(&mut self, text: &str, lone: bool, span: Span) -> Value {
        if lone {
            return self.problem(
                span,
                "a string with a lone UTF-16 surrogate, which lyite strings cannot hold",
            );
        }
        self.lit_str(text)
    }

    fn regex_literal(&mut self, r: &'static RegExpLiteral<'static>) -> Value {
        let raw = r.raw.as_ref().map(|s| s.as_str()).unwrap_or("");
        let at = raw.rfind('/').unwrap_or(0);
        json!({"k": "regex", "src": &raw[1..at], "flags": &raw[at + 1..]})
    }

    fn template(&mut self, t: &'static TemplateLiteral<'static>, l: &Scopes) -> Value {
        if t.expressions.is_empty() {
            let q = &t.quasis[0];
            let text = q.value.cooked.as_ref().map(|s| s.as_str()).unwrap_or("");
            return self.string_lit(text, q.lone_surrogates, q.span);
        }
        let mut parts: Vec<Value> = Vec::new();
        parts.push(self.template_text(&t.quasis[0]));
        for (i, x) in t.expressions.iter().enumerate() {
            parts.push(self.expr(x, l));
            parts.push(self.template_text(&t.quasis[i + 1]));
        }
        json!({"k": "tpl", "parts": parts})
    }

    fn template_text(&mut self, q: &'static TemplateElement<'static>) -> Value {
        let text = q.value.cooked.as_ref().map(|s| s.as_str()).unwrap_or("");
        if q.lone_surrogates {
            return self.string_lit(text, true, q.span);
        }
        json!(text)
    }

    pub fn args(&mut self, list: &'static [Argument<'static>], l: &Scopes) -> Vec<Value> {
        list.iter()
            .map(|a| match a {
                Argument::SpreadElement(s) => {
                    let v = self.expr(&s.argument, l);
                    json!({"k": "spread", "v": v})
                }
                other => self.expr(other.to_expression(), l),
            })
            .collect()
    }

    /// A member or call on the spine of an optional chain, with whether an optional `?.` is on it.
    fn spine(&mut self, e: &'static Ex, l: &Scopes, in_chain: bool) -> (Value, bool) {
        match e {
            Expression::StaticMemberExpression(m) => self.static_member(m, l, in_chain),
            Expression::ComputedMemberExpression(m) => self.computed_member(m, l, in_chain),
            Expression::PrivateFieldExpression(m) => self.private_field(m, l, in_chain),
            Expression::CallExpression(c) => self.call(c, l, in_chain),
            Expression::TSNonNullExpression(n) if in_chain => self.spine(&n.expression, l, true),
            other => (self.expr(other, l), false),
        }
    }

    fn member_in(&mut self, m: &'static MemberExpression<'static>, l: &Scopes, in_chain: bool) -> (Value, bool) {
        match m {
            MemberExpression::StaticMemberExpression(m) => self.static_member(m, l, in_chain),
            MemberExpression::ComputedMemberExpression(m) => self.computed_member(m, l, in_chain),
            MemberExpression::PrivateFieldExpression(m) => self.private_field(m, l, in_chain),
        }
    }

    fn static_member(
        &mut self,
        m: &'static StaticMemberExpression<'static>,
        l: &Scopes,
        in_chain: bool,
    ) -> (Value, bool) {
        let probing = std::mem::take(&mut self.probe);
        let used = self.used.take().unwrap_or(m.span);
        if !probing {
            if let Some(full) = self.missing_member(&m.object, m.property.name.as_str(), l) {
                return (
                    self.problem(used, &format!("{full} is not implemented in lyite")),
                    false,
                );
            }
        }
        if let (Expression::ImportMeta(_), "url") = (&m.object, m.property.name.as_str()) {
            let f = self.cur;
            self.ship_files_beside(f);
            let url = format!(
                "file:///{}",
                f.rel.split('/').map(percent_encode).collect::<Vec<_>>().join("/")
            );
            return (self.lit_str(&url), false);
        }
        let (o, inner) = self.chain_object(&m.object, l, in_chain);
        let chain = in_chain && (m.optional || inner);
        (
            json!({"k": "get", "o": o, "p": {"k": "lit", "v": m.property.name.as_str()}, "opt": m.optional, "chain": chain}),
            m.optional || inner,
        )
    }

    fn computed_member(
        &mut self,
        m: &'static ComputedMemberExpression<'static>,
        l: &Scopes,
        in_chain: bool,
    ) -> (Value, bool) {
        let probing = std::mem::take(&mut self.probe);
        let used = self.used.take().unwrap_or(m.span);
        if let (false, Expression::StringLiteral(s)) = (probing, &m.expression) {
            if let Some(full) = self.missing_member(&m.object, s.value.as_str(), l) {
                return (
                    self.problem(used, &format!("{full} is not implemented in lyite")),
                    false,
                );
            }
        }
        let (o, inner) = self.chain_object(&m.object, l, in_chain);
        let p = self.expr(&m.expression, l);
        let chain = in_chain && (m.optional || inner);
        (
            json!({"k": "get", "o": o, "p": p, "opt": m.optional, "chain": chain}),
            m.optional || inner,
        )
    }

    fn private_field(
        &mut self,
        m: &'static PrivateFieldExpression<'static>,
        l: &Scopes,
        in_chain: bool,
    ) -> (Value, bool) {
        self.probe = false;
        self.used = None;
        let (o, inner) = self.chain_object(&m.object, l, in_chain);
        (
            json!({"k": "get", "o": o, "p": {"k": "lit", "v": format!("#{}", m.field.name)}, "opt": false}),
            m.optional || inner,
        )
    }

    fn chain_object(&mut self, e: &'static Ex, l: &Scopes, in_chain: bool) -> (Value, bool) {
        if in_chain {
            return self.spine(e, l, true);
        }
        (self.expr(e, l), false)
    }

    fn call(&mut self, c: &'static CallExpression<'static>, l: &Scopes, in_chain: bool) -> (Value, bool) {
        self.probe = false;
        self.used = None;
        if let Expression::StaticMemberExpression(m) = &c.callee {
            if matches!(m.object, Expression::ImportMeta(_)) && m.property.name == "glob" {
                return (self.glob(c, l), false);
            }
        }
        if let Expression::Super(_) = &c.callee {
            let a = self.args(&c.arguments, l);
            return (json!({"k": "super-call", "a": a}), false);
        }
        if matches!(
            c.callee,
            Expression::Identifier(_) | Expression::StaticMemberExpression(_) | Expression::ComputedMemberExpression(_)
        ) {
            self.used = Some(c.span);
        }
        let (f, inner) = self.chain_object(&c.callee, l, in_chain);
        self.used = None;
        self.probe = false;
        let a = self.args(&c.arguments, l);
        let chain = in_chain && (c.optional || inner);
        (
            json!({"k": "call", "f": f, "a": a, "opt": c.optional, "chain": chain}),
            c.optional || inner,
        )
    }

    fn import_call(&mut self, i: &'static ImportExpression<'static>, l: &Scopes) -> Value {
        let spec: Option<String> = match &i.source {
            Expression::StringLiteral(s) => Some(s.value.to_string()),
            Expression::TemplateLiteral(t) if t.expressions.is_empty() => {
                t.quasis[0].value.cooked.as_ref().map(|c| c.to_string())
            }
            _ => None,
        };
        if let Some(spec) = spec {
            let from = self.cur.path.clone();
            if let Some(file) = self.module_file(&spec, &from) {
                self.init_of(&file, i.span);
                let ns = self.ns_of(&file, i.span);
                return json!({"k": "import", "a": [], "ns": ns});
            }
        }
        let mut a = vec![self.expr(&i.source, l)];
        if let Some(o) = &i.options {
            a.push(self.expr(o, l));
        }
        json!({"k": "import", "a": a})
    }

    /// The target of an assignment, `delete` or update.
    pub fn target_expr(&mut self, e: &'static Ex, l: &Scopes) -> Value {
        match e {
            Expression::TSAsExpression(x) => self.target_expr(&x.expression, l),
            Expression::TSNonNullExpression(x) => self.target_expr(&x.expression, l),
            Expression::Identifier(i) => {
                if i.name == "yield" {
                    return self.problem(i.span, "yield used as a name in strict code");
                }
                self.resolve_ident(i.name.as_str(), i.span, l, false)
            }
            Expression::StaticMemberExpression(_)
            | Expression::ComputedMemberExpression(_)
            | Expression::PrivateFieldExpression(_) => self.expr(e, l),
            other => {
                let span = other.span();
                self.problem(span, "unsupported assignment target")
            }
        }
    }

    pub fn simple_target(&mut self, t: &'static SimpleAssignmentTarget<'static>, l: &Scopes) -> Value {
        match t {
            SimpleAssignmentTarget::AssignmentTargetIdentifier(i) => {
                if i.name == "yield" {
                    return self.problem(i.span, "yield used as a name in strict code");
                }
                self.resolve_ident(i.name.as_str(), i.span, l, false)
            }
            SimpleAssignmentTarget::TSAsExpression(x) => self.target_expr(&x.expression, l),
            SimpleAssignmentTarget::TSNonNullExpression(x) => self.target_expr(&x.expression, l),
            SimpleAssignmentTarget::TSSatisfiesExpression(x) => self.target_expr(&x.expression, l),
            SimpleAssignmentTarget::TSTypeAssertion(x) => self.target_expr(&x.expression, l),
            other => {
                let m = other.to_member_expression();
                self.member_target(m, l)
            }
        }
    }

    fn member_target(&mut self, m: &'static MemberExpression<'static>, l: &Scopes) -> Value {
        self.member_in(m, l, false).0
    }

    pub fn assign_target(&mut self, t: &'static AssignmentTarget<'static>, l: &Scopes) -> Value {
        match t {
            AssignmentTarget::ArrayAssignmentTarget(_) | AssignmentTarget::ObjectAssignmentTarget(_) => {
                let pat = self.assign_pattern(t, l);
                json!({"k": "pattern", "pat": pat})
            }
            other => {
                let s = other.to_simple_assignment_target();
                self.simple_target(s, l)
            }
        }
    }

    /// The left side of a destructuring assignment: each leaf is any assignable place, not a new name.
    pub fn assign_pattern(&mut self, t: &'static AssignmentTarget<'static>, l: &Scopes) -> Value {
        match t {
            AssignmentTarget::ArrayAssignmentTarget(a) => {
                let mut items: Vec<Value> = Vec::new();
                let mut rest: Option<Value> = None;
                for e in a.elements.iter() {
                    match e {
                        None => items.push(Value::Null),
                        Some(AssignmentTargetMaybeDefault::AssignmentTargetWithDefault(d)) => {
                            let pat = self.assign_pattern(&d.binding, l);
                            let def = self.expr(&d.init, l);
                            items.push(json!({"pat": pat, "def": def}));
                        }
                        Some(other) => {
                            let pat = self.assign_pattern(other.to_assignment_target(), l);
                            items.push(json!({"pat": pat}));
                        }
                    }
                }
                if let Some(r) = &a.rest {
                    rest = Some(self.assign_pattern(&r.target, l));
                }
                let mut m = Map::new();
                m.insert("k".into(), json!("arr"));
                m.insert("items".into(), Value::Array(items));
                rest_of(&mut m, rest);
                Value::Object(m)
            }
            AssignmentTarget::ObjectAssignmentTarget(o) => {
                let mut props: Vec<Value> = Vec::new();
                for p in o.properties.iter() {
                    match p {
                        AssignmentTargetProperty::AssignmentTargetPropertyIdentifier(p) => {
                            let name = p.binding.name.to_string();
                            let pat = if has(l, &name) {
                                json!({"k": "id", "n": name})
                            } else {
                                let t = self.resolve_ident(&name, p.binding.span, l, false);
                                json!({"k": "target", "t": t})
                            };
                            let mut m = Map::new();
                            m.insert("key".into(), json!(name));
                            m.insert("pat".into(), pat);
                            if let Some(d) = &p.init {
                                m.insert("def".into(), self.expr(d, l));
                            }
                            props.push(Value::Object(m));
                        }
                        AssignmentTargetProperty::AssignmentTargetPropertyProperty(p) => {
                            let mut m = self.pattern_key(&p.name, p.computed, l);
                            match &p.binding {
                                AssignmentTargetMaybeDefault::AssignmentTargetWithDefault(d) => {
                                    m.insert("pat".into(), self.assign_pattern(&d.binding, l));
                                    m.insert("def".into(), self.expr(&d.init, l));
                                }
                                other => {
                                    m.insert("pat".into(), self.assign_pattern(other.to_assignment_target(), l));
                                }
                            }
                            props.push(Value::Object(m));
                        }
                    }
                }
                let mut rest = None;
                if let Some(r) = &o.rest {
                    rest = Some(self.assign_pattern(&r.target, l));
                }
                let mut m = Map::new();
                m.insert("k".into(), json!("obj"));
                m.insert("props".into(), Value::Array(props));
                rest_of(&mut m, rest);
                Value::Object(m)
            }
            AssignmentTarget::AssignmentTargetIdentifier(i) if has(l, i.name.as_str()) => {
                json!({"k": "id", "n": i.name.as_str()})
            }
            other => {
                let t = self.assign_target(other, l);
                json!({"k": "target", "t": t})
            }
        }
    }

    /// The name a property of a pattern reads: written out, or computed, which is evaluated when it binds.
    pub fn pattern_key(
        &mut self,
        key: &'static PropertyKey<'static>,
        computed: bool,
        l: &Scopes,
    ) -> Map<String, Value> {
        let mut m = Map::new();
        if computed {
            if let Some(e) = key.as_expression() {
                m.insert("ck".into(), self.expr(e, l));
                return m;
            }
        }
        match key {
            PropertyKey::StaticIdentifier(i) => {
                m.insert("key".into(), json!(i.name.as_str()));
            }
            PropertyKey::PrivateIdentifier(i) => {
                m.insert("key".into(), json!(format!("#{}", i.name)));
            }
            PropertyKey::StringLiteral(s) => {
                m.insert("key".into(), json!(s.value.as_str()));
            }
            PropertyKey::NumericLiteral(n) => {
                m.insert("key".into(), json!(number(n.value)));
            }
            PropertyKey::BigIntLiteral(b) => {
                m.insert("key".into(), json!(b.value.as_str()));
            }
            PropertyKey::TemplateLiteral(t) if t.expressions.is_empty() => {
                let c = t.quasis[0].value.cooked.as_ref().map(|s| s.as_str()).unwrap_or("");
                m.insert("key".into(), json!(c));
            }
            other => {
                let span = other.span();
                self.problem(span, "destructuring member");
                m.insert("key".into(), json!(""));
            }
        }
        m
    }

    /// A binding pattern; the names it declares are added to `declare`.
    pub fn pattern(&mut self, p: &'static BindingPattern<'static>, l: &Scopes, declare: Option<&Scope>) -> Value {
        match p {
            BindingPattern::BindingIdentifier(i) => {
                if let Some(d) = declare {
                    d.borrow_mut().insert(i.name.to_string());
                }
                json!({"k": "id", "n": i.name.as_str()})
            }
            BindingPattern::ObjectPattern(o) => {
                let mut props: Vec<Value> = Vec::new();
                for prop in o.properties.iter() {
                    let mut m = if prop.shorthand {
                        let mut m = Map::new();
                        let name = match &prop.key {
                            PropertyKey::StaticIdentifier(i) => i.name.to_string(),
                            _ => String::new(),
                        };
                        m.insert("key".into(), json!(name));
                        m
                    } else {
                        self.pattern_key(&prop.key, prop.computed, l)
                    };
                    let (inner, def) = split_default(&prop.value);
                    m.insert("pat".into(), self.pattern(inner, l, declare));
                    if let Some(d) = def {
                        m.insert("def".into(), self.expr(d, l));
                    }
                    props.push(Value::Object(m));
                }
                let mut rest = None;
                if let Some(r) = &o.rest {
                    rest = Some(self.pattern(&r.argument, l, declare));
                }
                let mut m = Map::new();
                m.insert("k".into(), json!("obj"));
                m.insert("props".into(), Value::Array(props));
                rest_of(&mut m, rest);
                Value::Object(m)
            }
            BindingPattern::ArrayPattern(a) => {
                let mut items: Vec<Value> = Vec::new();
                for el in a.elements.iter() {
                    match el {
                        None => items.push(Value::Null),
                        Some(el) => {
                            let (inner, def) = split_default(el);
                            let mut m = Map::new();
                            m.insert("pat".into(), self.pattern(inner, l, declare));
                            if let Some(d) = def {
                                m.insert("def".into(), self.expr(d, l));
                            }
                            items.push(Value::Object(m));
                        }
                    }
                }
                let mut rest = None;
                if let Some(r) = &a.rest {
                    rest = Some(self.pattern(&r.argument, l, declare));
                }
                let mut m = Map::new();
                m.insert("k".into(), json!("arr"));
                m.insert("items".into(), Value::Array(items));
                rest_of(&mut m, rest);
                Value::Object(m)
            }
            BindingPattern::AssignmentPattern(a) => {
                let span = a.span;
                self.problem(span, "assignment pattern");
                json!({"k": "id", "n": "_"})
            }
        }
    }

    fn obj_prop(&mut self, p: &'static ObjectPropertyKind<'static>, l: &Scopes) -> Value {
        match p {
            ObjectPropertyKind::SpreadProperty(s) => {
                let v = self.expr(&s.argument, l);
                json!({"k": "spread", "v": v})
            }
            ObjectPropertyKind::ObjectProperty(p) => {
                let key = self.prop_name(&p.key, p.computed, l);
                if p.method || p.kind != PropertyKind::Init {
                    let Expression::FunctionExpression(f) = &p.value else {
                        return self.problem(p.span, "object member");
                    };
                    let fnv = with(self.fn_(FnNode::Func(f), l, false, p.span), "method", json!(true));
                    return match p.kind {
                        PropertyKind::Get => json!({"k": "getter", "key": key, "fn": fnv}),
                        PropertyKind::Set => json!({"k": "setter", "key": key, "fn": fnv}),
                        PropertyKind::Init => {
                            json!({"k": "prop", "key": key, "v": {"k": "fn", "fn": fnv}})
                        }
                    };
                }
                if p.shorthand {
                    let name = match &p.key {
                        PropertyKey::StaticIdentifier(i) => i.name.to_string(),
                        _ => String::new(),
                    };
                    let v = match &p.value {
                        Expression::Identifier(i) => self.resolve_ident(i.name.as_str(), i.span, l, false),
                        other => self.expr(other, l),
                    };
                    return json!({"k": "prop", "key": {"k": "lit", "v": name}, "v": v});
                }
                let v = self.expr(&p.value, l);
                json!({"k": "prop", "key": key, "v": v})
            }
        }
    }

    pub fn prop_name(&mut self, key: &'static PropertyKey<'static>, computed: bool, l: &Scopes) -> Value {
        match key {
            PropertyKey::StaticIdentifier(i) => self.lit_str(i.name.as_str()),
            PropertyKey::PrivateIdentifier(i) => self.lit_str(&format!("#{}", i.name)),
            PropertyKey::StringLiteral(s) => self.string_lit(&s.value, s.lone_surrogates, s.span),
            PropertyKey::NumericLiteral(n) if computed => self.lit_num(n.value),
            PropertyKey::NumericLiteral(n) => self.lit_str(&number(n.value)),
            other => match other.as_expression() {
                Some(Expression::TemplateLiteral(t)) if t.expressions.is_empty() => {
                    let c = t.quasis[0].value.cooked.as_ref().map(|s| s.as_str()).unwrap_or("");
                    self.string_lit(c, t.quasis[0].lone_surrogates, t.span)
                }
                Some(e) => self.expr(e, l),
                None => {
                    let span = other.span();
                    self.problem(span, "property name")
                }
            },
        }
    }

    fn is_string_raw(&mut self, tag: &'static Ex, l: &Scopes) -> bool {
        match tag {
            Expression::StaticMemberExpression(m) => {
                matches!(&m.object, Expression::Identifier(i) if i.name == "String") && m.property.name == "raw"
            }
            Expression::Identifier(i) => self.constant_string_raw(i.name.as_str(), l, 0),
            _ => false,
        }
    }

    /// A module constant that is `String.raw` (`const css = String.raw`).
    fn constant_string_raw(&mut self, name: &str, l: &Scopes, depth: u32) -> bool {
        if depth > 4 || has(l, name) {
            return false;
        }
        use super::store::{Binding, DeclKind};
        let Some(Binding::Decls(list)) = self.cur.scope.get(name) else {
            return false;
        };
        let Some(first) = list.first() else { return false };
        let DeclKind::Var(d, kind) = first.kind else {
            return false;
        };
        if kind != VariableDeclarationKind::Const {
            return false;
        }
        match &d.init {
            Some(Expression::StaticMemberExpression(m)) => {
                matches!(&m.object, Expression::Identifier(i) if i.name == "String") && m.property.name == "raw"
            }
            Some(Expression::Identifier(i)) => self.constant_string_raw(i.name.as_str(), l, depth + 1),
            _ => false,
        }
    }

    fn tagged_template(&mut self, n: &'static TaggedTemplateExpression<'static>, l: &Scopes) -> Value {
        let f = self.expr(&n.tag, l);
        let q = &n.quasi;
        let obj = self.template_object(n);
        let mut a = vec![obj];
        for x in q.expressions.iter() {
            a.push(self.expr(x, l));
        }
        json!({"k": "call", "f": f, "a": a})
    }

    /// The strings of a tagged template: one frozen array per place in the source, made the first time that place
    /// runs.
    fn template_object(&mut self, n: &'static TaggedTemplateExpression<'static>) -> Value {
        let f = self.cur;
        let id = format!("{}#`@{}", f.rel, f.pos16(n.quasi.span.start));
        if !self.out.globals.contains_key(&id) {
            let q = &n.quasi;
            let cooked: Vec<Value> = q
                .quasis
                .iter()
                .map(|p| match &p.value.cooked {
                    None => undef(),
                    Some(c) => self.string_lit(c.as_str(), p.lone_surrogates, p.span),
                })
                .collect();
            let raw: Vec<Value> = q
                .quasis
                .iter()
                .map(|p| self.string_lit(&raw_text(p.value.raw.as_str()), p.lone_surrogates, p.span))
                .collect();
            let object = |name: &str, a: Vec<Value>| json!({"k": "call", "f": {"k": "get", "o": {"k": "global", "n": "Object"}, "p": {"k": "lit", "v": name}}, "a": a});
            let frozen_raw = object("freeze", vec![json!({"k": "arr", "items": raw})]);
            let strings = object(
                "defineProperty",
                vec![
                    json!({"k": "arr", "items": cooked}),
                    json!({"k": "lit", "v": "raw"}),
                    json!({"k": "obj", "props": [{"k": "prop", "key": {"k": "lit", "v": "value"}, "v": frozen_raw}]}),
                ],
            );
            self.out.globals.insert(
                id.clone(),
                super::ctx::Packed::new(&json!({"init": object("freeze", vec![strings])})),
            );
        }
        json!({"k": "ref", "id": id})
    }

    // ---- JSX ------------------------------------------------------------------------------------------------

    pub fn jsx(&mut self, e: &'static Ex, l: &Scopes) -> Value {
        match e {
            Expression::JSXFragment(f) => {
                let children = self.jsx_children(&f.children, l);
                json!({"k": "el", "type": {"k": "react", "n": "Fragment"}, "props": [], "children": children})
            }
            Expression::JSXElement(el) => self.jsx_element(el, l),
            _ => undef(),
        }
    }

    fn jsx_element(&mut self, el: &'static JSXElement<'static>, l: &Scopes) -> Value {
        let open = &el.opening_element;
        let tag_text = {
            let s = open.name.span();
            self.cur.text[s.start as usize..s.end as usize].to_string()
        };
        let ty = if tag_text.chars().next().is_some_and(|c| c.is_ascii_lowercase()) && !tag_text.contains('.') {
            self.lit_str(&tag_text)
        } else {
            self.jsx_name(&open.name, l)
        };
        let mut props: Vec<Value> = Vec::new();
        for a in open.attributes.iter() {
            match a {
                JSXAttributeItem::SpreadAttribute(s) => {
                    let v = self.expr(&s.argument, l);
                    props.push(json!({"k": "spread", "v": v}));
                }
                JSXAttributeItem::Attribute(a) => {
                    let name = {
                        let s = a.name.span();
                        self.cur.text[s.start as usize..s.end as usize].to_string()
                    };
                    let v = match &a.value {
                        None => self.lit(Value::Bool(true)),
                        Some(JSXAttributeValue::StringLiteral(s)) => {
                            let raw = &self.cur.text[s.span.start as usize + 1..s.span.end as usize - 1];
                            self.lit_str(&decode_entities(raw))
                        }
                        Some(JSXAttributeValue::ExpressionContainer(c)) => match c.expression.as_expression() {
                            Some(x) => self.expr(x, l),
                            None => undef(),
                        },
                        Some(JSXAttributeValue::Element(x)) => self.jsx_element(x, l),
                        Some(JSXAttributeValue::Fragment(f)) => {
                            let children = self.jsx_children(&f.children, l);
                            json!({"k": "el", "type": {"k": "react", "n": "Fragment"}, "props": [], "children": children})
                        }
                    };
                    props.push(json!({"k": "prop", "key": {"k": "lit", "v": name}, "v": v}));
                }
            }
        }
        let children = if el.closing_element.is_some() {
            self.jsx_children(&el.children, l)
        } else {
            Vec::new()
        };
        json!({"k": "el", "type": ty, "props": props, "children": children})
    }

    fn jsx_name(&mut self, n: &'static JSXElementName<'static>, l: &Scopes) -> Value {
        match n {
            JSXElementName::Identifier(i) => self.resolve_ident(i.name.as_str(), i.span, l, false),
            JSXElementName::IdentifierReference(i) => self.resolve_ident(i.name.as_str(), i.span, l, false),
            JSXElementName::ThisExpression(_) => json!({"k": "this"}),
            JSXElementName::MemberExpression(m) => self.jsx_member(m, l),
            JSXElementName::NamespacedName(n) => {
                let span = n.span;
                self.problem(span, "unsupported expression JsxNamespacedName")
            }
        }
    }

    fn jsx_member(&mut self, m: &'static JSXMemberExpression<'static>, l: &Scopes) -> Value {
        let o = match &m.object {
            JSXMemberExpressionObject::IdentifierReference(i) => self.resolve_ident(i.name.as_str(), i.span, l, false),
            JSXMemberExpressionObject::ThisExpression(_) => json!({"k": "this"}),
            JSXMemberExpressionObject::MemberExpression(x) => self.jsx_member(x, l),
        };
        json!({"k": "get", "o": o, "p": {"k": "lit", "v": m.property.name.as_str()}, "opt": false, "chain": false})
    }

    fn jsx_children(&mut self, list: &'static [JSXChild<'static>], l: &Scopes) -> Vec<Value> {
        let mut out: Vec<Value> = Vec::new();
        for c in list {
            match c {
                JSXChild::Text(t) => {
                    let raw = &self.cur.text[t.span.start as usize..t.span.end as usize];
                    let text = jsx_text(raw);
                    if !text.is_empty() {
                        out.push(self.lit_str(&text));
                    }
                }
                JSXChild::ExpressionContainer(c) => {
                    if let Some(x) = c.expression.as_expression() {
                        out.push(self.expr(x, l));
                    }
                }
                JSXChild::Spread(s) => {
                    let v = self.expr(&s.expression, l);
                    out.push(json!({"k": "spread", "v": v}));
                }
                JSXChild::Element(el) => out.push(self.jsx_element(el, l)),
                JSXChild::Fragment(f) => {
                    let children = self.jsx_children(&f.children, l);
                    out.push(
                        json!({"k": "el", "type": {"k": "react", "n": "Fragment"}, "props": [], "children": children}),
                    );
                }
            }
        }
        out
    }
}

/// A pattern element's pattern and the default it has: `a = 1` is `a` with `1`.
fn split_default<'a, 'b>(p: &'b BindingPattern<'a>) -> (&'b BindingPattern<'a>, Option<&'b Expression<'a>>) {
    match p {
        BindingPattern::AssignmentPattern(a) => (&a.left, Some(&a.right)),
        other => (other, None),
    }
}

/// A `...rest` of a pattern: a plain name stays a name; anything else is a pattern of its own.
fn rest_of(m: &mut Map<String, Value>, rest: Option<Value>) {
    let Some(r) = rest else { return };
    if kind_of(&r) == "id" {
        m.insert("rest".into(), r["n"].clone());
    } else {
        m.insert("rp".into(), r);
    }
}

/// A function's `name` where it is written: a function or arrow without one of its own takes the variable's.
pub fn named(mut e: Value, name: Option<&str>) -> Value {
    let Some(name) = name else { return e };
    let k = kind_of(&e).to_string();
    let field = match k.as_str() {
        "fn" => "fn",
        "class" => "cls",
        _ => return e,
    };
    if let Some(Value::Object(inner)) = e.get_mut(field) {
        if !inner.contains_key("name") {
            inner.insert("name".into(), json!(name));
        }
    }
    e
}

fn raw_text(s: &str) -> String {
    s.replace("\r\n", "\n").replace('\r', "\n")
}

fn percent_encode(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.!~*'()".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// JSX text: lines are trimmed and joined with one space, exactly as the JSX transform does.
pub fn jsx_text(raw: &str) -> String {
    let lines: Vec<&str> = raw.split(['\n', '\r']).collect();
    // `\r\n` splits into an empty line between the two: join them back.
    let mut joined: Vec<String> = Vec::new();
    let mut it = raw.chars().peekable();
    let mut cur = String::new();
    while let Some(c) = it.next() {
        if c == '\r' {
            if it.peek() == Some(&'\n') {
                it.next();
            }
            joined.push(std::mem::take(&mut cur));
        } else if c == '\n' {
            joined.push(std::mem::take(&mut cur));
        } else {
            cur.push(c);
        }
    }
    joined.push(cur);
    let _ = lines;
    let n = joined.len();
    let mut out = String::new();
    for (i, line) in joined.iter().enumerate() {
        let mut t = line.replace('\t', " ");
        if i != 0 {
            t = t.trim_start_matches(' ').to_string();
        }
        if i != n - 1 {
            t = t.trim_end_matches(' ').to_string();
        }
        if !t.is_empty() {
            if !out.is_empty() {
                out.push(' ');
            }
            out.push_str(&t);
        }
    }
    decode_entities(&out)
}

pub fn decode_entities(s: &str) -> String {
    let mut out = String::new();
    let bytes: Vec<char> = s.chars().collect();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == '&' {
            if let Some(end) = bytes[i + 1..].iter().position(|c| *c == ';') {
                let name: String = bytes[i + 1..i + 1 + end].iter().collect();
                if let Some(r) = entity(&name) {
                    out.push_str(&r);
                    i += end + 2;
                    continue;
                }
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    out
}

fn entity(name: &str) -> Option<String> {
    if let Some(num) = name.strip_prefix('#') {
        let code = if let Some(h) = num.strip_prefix(['x', 'X']) {
            if h.is_empty() || !h.chars().all(|c| c.is_ascii_hexdigit()) {
                return None;
            }
            u32::from_str_radix(h, 16).ok()?
        } else {
            if num.is_empty() || !num.chars().all(|c| c.is_ascii_digit()) {
                return None;
            }
            num.parse().ok()?
        };
        return char::from_u32(code).map(|c| c.to_string());
    }
    if name.is_empty() || !name.chars().all(|c| c.is_ascii_alphabetic()) {
        return None;
    }
    let r = match name.to_ascii_lowercase().as_str() {
        "amp" => "&",
        "lt" => "<",
        "gt" => ">",
        "quot" => "\"",
        "apos" => "'",
        "nbsp" => "\u{a0}",
        "mdash" => "—",
        "ndash" => "–",
        "hellip" => "…",
        "copy" => "©",
        "middot" => "·",
        "rsquo" => "’",
        "lsquo" => "‘",
        "rdquo" => "”",
        "ldquo" => "“",
        "times" => "×",
        "rarr" => "→",
        "larr" => "←",
        "bull" => "•",
        _ => return None,
    };
    Some(r.to_string())
}

/// `a || b || c || …` written flat when it is long: the operands left to right, or nothing when it is short.
fn logical_run(n: &'static LogicalExpression<'static>) -> Option<Vec<&'static Ex>> {
    let mut operands: Vec<&'static Ex> = vec![&n.right];
    let mut at: &'static Ex = &n.left;
    while let Expression::LogicalExpression(x) = at {
        if x.operator != n.operator {
            break;
        }
        operands.push(&x.right);
        at = &x.left;
    }
    operands.push(at);
    if operands.len() > LONG_RUN {
        operands.reverse();
        Some(operands)
    } else {
        None
    }
}

fn binary_run(n: &'static BinaryExpression<'static>) -> Option<Vec<&'static Ex>> {
    let mut operands: Vec<&'static Ex> = vec![&n.right];
    let mut at: &'static Ex = &n.left;
    while let Expression::BinaryExpression(x) = at {
        if x.operator != n.operator {
            break;
        }
        operands.push(&x.right);
        at = &x.left;
    }
    operands.push(at);
    if operands.len() > LONG_RUN {
        operands.reverse();
        Some(operands)
    } else {
        None
    }
}

/// A program's loader reads nesting only so deep: a run longer than this is written flat.
const LONG_RUN: usize = 16;

#[allow(dead_code)]
fn unused(_: &Value) -> Value {
    var("")
}
