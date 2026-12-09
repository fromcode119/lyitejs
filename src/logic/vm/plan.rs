//! Which parts of a function the register machine runs itself, and which names it keeps in registers.
//!
//! A name lives in a register unless something the machine does not run itself can see it: a function or a class
//! written inside, or a part of the body left to the compiled closures. Those names stay in the function's scope,
//! where the closures and the inner functions find them as they always did. A part is left to the closures when the
//! machine has no instruction for it, or when it is a block that would need a scope of its own (it declares a name
//! kept in a scope). Which names are kept depends on which parts are left, and the other way round, so both are
//! worked out together until they no longer change.

use crate::logic::jstr::Str;
use std::collections::HashSet;

use super::super::ir::{Cls, Func, Lit, Param, Pat, TplPart, E, S};

/// What the machine makes of a function, decided when the function is laid out.
pub struct Plan {
    /// The nodes (expressions, statements, patterns) the compiled closures run, by address.
    pub(crate) fallback: HashSet<usize>,
    /// The names kept in the function's scope rather than in registers.
    pub(crate) captured: HashSet<Str>,
    /// The instructions, made the first time the function runs.
    pub(crate) code: std::cell::OnceCell<Box<super::Code>>,
    /// How many registers the names take, from the layout.
    pub(crate) named: std::cell::Cell<u32>,
}

impl Plan {
    #[inline]
    pub(crate) fn falls_back<T>(&self, node: &T) -> bool {
        self.fallback.contains(&(node as *const T as usize))
    }
}

/// Whether the register machine runs functions at all: it does unless `LYITE_VM=0`, which leaves every function to
/// the compiled closures.
pub fn enabled() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("LYITE_VM").is_none_or(|v| v != "0"))
}

/// The plan for a function about to be laid out, or `None` when the machine does not run it.
pub fn plan(f: &Func, params: &[Param], body: &[S]) -> Option<Plan> {
    if !enabled() || f.gen || f.is_async || f.args || f.no_vm.get() {
        return None;
    }
    let mut inner = HashSet::new();
    let mut seen = Inner(&mut inner);
    for p in params {
        seen.pat(&p.pat);
        if let Some(d) = &p.def {
            seen.expr(d);
        }
    }
    seen.stmts(body);
    let mut captured = inner.clone();
    loop {
        let mut p = Planner {
            captured: &captured,
            fallback: HashSet::new(),
            names: HashSet::new(),
        };
        for param in params {
            if !matches!(param.pat, Pat::Id { .. }) {
                p.fall_p(&param.pat);
            }
            if let Some(d) = &param.def {
                p.expr(d);
            }
        }
        if !p.stmts(body) {
            return None;
        }
        let Planner { fallback, names, .. } = p;
        let mut next = inner.clone();
        next.extend(names);
        if next.len() == captured.len() {
            return Some(Plan {
                fallback,
                captured,
                code: std::cell::OnceCell::new(),
                named: std::cell::Cell::new(0),
            });
        }
        captured = next;
    }
}

struct Planner<'a> {
    captured: &'a HashSet<Str>,
    fallback: HashSet<usize>,
    /// Every name the parts left to the closures read or declare.
    names: HashSet<Str>,
}

impl Planner<'_> {
    fn fall_e(&mut self, e: &E) {
        self.fallback.insert(e as *const E as usize);
        Names(&mut self.names).expr(e);
    }

    fn fall_s(&mut self, s: &S) {
        self.fallback.insert(s as *const S as usize);
        Names(&mut self.names).stmt(s);
    }

    fn fall_p(&mut self, p: &Pat) {
        self.fallback.insert(p as *const Pat as usize);
        Names(&mut self.names).pat(p);
    }

    /// Plans a list of statements; `false` when one of them can only run as part of a larger part left to the
    /// closures (it leaves itself with a `break` or `continue`).
    fn stmts(&mut self, body: &[S]) -> bool {
        let mut ok = true;
        for s in body {
            ok &= self.stmt(s);
        }
        ok
    }

    /// A block's statements, when the block needs no scope of its own.
    fn block(&mut self, body: &[S]) -> bool {
        let mut names = Vec::new();
        body_names(body, &mut names);
        if names.iter().any(|n| self.captured.contains(n)) {
            return false;
        }
        self.stmts(body)
    }

    fn stmt(&mut self, s: &S) -> bool {
        let native = match s {
            S::Let { pat, v } => {
                self.expr(v);
                if !matches!(pat, Pat::Id { .. }) && !self.bound(pat) {
                    self.fall_p(pat);
                }
                true
            }
            S::Ret { v } | S::Expr { v } | S::Throw { v } => {
                self.expr(v);
                true
            }
            S::If { c, t, e, .. } => {
                self.expr(c);
                let t = self.block(t);
                let e = self.block(e);
                t && e
            }
            S::Block { body, .. } => self.block(body),
            S::For {
                init, c, step, body, ..
            } => {
                let mut names = Vec::new();
                body_names(init, &mut names);
                if names.iter().any(|n| self.captured.contains(n)) {
                    false
                } else {
                    let i = self.stmts(init);
                    self.expr(c);
                    self.expr(step);
                    let b = self.block(body);
                    i && b
                }
            }
            S::While { c, body, .. } | S::Do { c, body, .. } => {
                self.expr(c);
                self.block(body)
            }
            // Its variable and the body's names are registers, unless something the machine does not run sees them.
            S::ForIn { pat, of, body, .. }
            | S::ForOf {
                pat,
                of,
                body,
                aw: false,
                ..
            } if matches!(pat, Pat::Id { .. }) || simple(pat) => {
                let mut names = Vec::new();
                pat_names(pat, &mut names);
                body_names(body, &mut names);
                if names.iter().any(|n| self.captured.contains(n)) {
                    false
                } else {
                    self.expr(of);
                    self.stmts(body)
                }
            }
            // An error, or a `return`, leaves it through the machine; a `break` or `continue` of a loop around it
            // cannot, and leaves the whole function to the closures.
            S::Try {
                body,
                param,
                handler,
                fin,
                ..
            } if !escapes(s) && param.as_deref().is_none_or(|p| matches!(p, Pat::Id { .. })) => {
                let mut names = Vec::new();
                if let Some(p) = param {
                    pat_names(p, &mut names);
                }
                if let Some(h) = handler {
                    body_names(h, &mut names);
                }
                if names.iter().any(|n| self.captured.contains(n)) {
                    false
                } else {
                    let b = self.block(body);
                    let h = handler.as_deref().is_none_or(|h| self.stmts(h));
                    let f = fin.as_deref().is_none_or(|f| self.block(f));
                    b && h && f
                }
            }
            S::Break { label: None } | S::Continue { label: None } => true,
            // The cases' own names would need a scope of their own, or a check that none is read before it is declared.
            S::Switch { v, cases, .. } if cases.iter().all(|c| c.body.iter().all(|s| !matches!(s, S::Let { .. }))) => {
                self.expr(v);
                let mut ok = true;
                for c in cases.iter() {
                    if let Some(t) = &c.test {
                        self.expr(t);
                    }
                    ok &= self.stmts(&c.body);
                }
                ok
            }
            _ => false,
        };
        if native {
            return true;
        }
        if escapes(s) {
            return false;
        }
        self.fall_s(s);
        true
    }

    /// Whether the machine binds `pat` itself: it is one of the patterns of [`simple`], and its names are in registers.
    fn bound(&self, pat: &Pat) -> bool {
        let mut names = Vec::new();
        pat_names(pat, &mut names);
        simple(pat) && !names.iter().any(|n| self.captured.contains(n))
    }

    fn exprs(&mut self, list: &[E]) {
        for e in list {
            self.expr(e);
        }
    }

    fn expr(&mut self, e: &E) {
        match e {
            E::Lit(Lit::Prim(_))
            | E::Undef
            | E::This
            | E::Ref { .. }
            | E::Global { .. }
            | E::Host { .. }
            | E::React { .. }
            | E::Var { .. }
            | E::Fn { .. } => {}
            E::Get { o, p, .. } if !matches!(**o, E::Super) => {
                self.expr(o);
                self.expr(p);
            }
            E::Call { f, a, .. } if callable(f) && !a.iter().any(|x| matches!(x, E::Spread { .. })) => {
                match &**f {
                    E::Get { o, p, .. } => {
                        self.expr(o);
                        self.expr(p);
                    }
                    f => self.expr(f),
                }
                self.exprs(a);
            }
            E::New { f, a } if !a.iter().any(|x| matches!(x, E::Spread { .. })) => {
                self.expr(f);
                self.exprs(a);
            }
            E::Cond { c, t, e } => {
                self.expr(c);
                self.expr(t);
                self.expr(e);
            }
            E::Un { op, a } if matches!(&**op, "typeof" | "!" | "-" | "+" | "~" | "void") => self.expr(a),
            E::Update { t, .. } if matches!(**t, E::Var { .. }) => {}
            E::Seq { items } | E::Chain { items, .. } => self.exprs(items),
            E::Logic { a, b, .. } | E::Bin { a, b, .. } => {
                self.expr(a);
                self.expr(b);
            }
            E::Assign { t, v, .. } if assignable(t) => {
                if let E::Get { o, p, .. } = &**t {
                    self.expr(o);
                    self.expr(p);
                }
                self.expr(v);
            }
            E::Arr { items } if !items.iter().any(|x| matches!(x, E::Spread { .. })) => self.exprs(items),
            E::Obj { props } if plain_object(props) => {
                for p in props.iter() {
                    match p {
                        E::Prop { v, .. } | E::Spread { v } => self.expr(v),
                        _ => {}
                    }
                }
            }
            E::Tpl { parts } => {
                for p in parts.iter() {
                    if let TplPart::Expr(x) = p {
                        self.expr(x);
                    }
                }
            }
            _ => self.fall_e(e),
        }
    }
}

/// A pattern of names, nested as deep as written, with no default, no computed key, no rest and no place to assign
/// to: what the machine binds into registers on its own.
fn simple(p: &Pat) -> bool {
    match p {
        Pat::Id { .. } => true,
        Pat::Obj { props, rest, rp } => {
            rest.is_none()
                && rp.is_none()
                && props
                    .iter()
                    .all(|x| x.computed.is_none() && x.def.is_none() && simple(&x.pat))
        }
        Pat::Arr { items, rest, rp } => {
            rest.is_none()
                && rp.is_none()
                && items
                    .iter()
                    .all(|i| i.as_ref().is_none_or(|i| i.def.is_none() && simple(&i.pat)))
        }
        Pat::Target { .. } => false,
    }
}

/// An object literal the machine makes itself: keys written in the code, and spreads; without a spread, no key
/// twice.
fn plain_object(props: &[E]) -> bool {
    let mut keys: Vec<&str> = Vec::new();
    let mut spread = false;
    for p in props {
        match p {
            E::Prop { key: k, .. } => match &**k {
                E::Lit(Lit::Prim(super::super::value::V::Str(s))) => keys.push(s),
                _ => return false,
            },
            E::Spread { .. } => spread = true,
            _ => return false,
        }
    }
    if !spread {
        let mut sorted = keys.clone();
        sorted.sort_unstable();
        sorted.dedup();
        if sorted.len() != keys.len() {
            return false;
        }
    }
    true
}

/// A callee the machine calls itself: a value, or a property of a value (not of `super`).
fn callable(f: &E) -> bool {
    match f {
        E::Super => false,
        E::Get { o, .. } => !matches!(**o, E::Super),
        _ => true,
    }
}

/// A place the machine assigns to itself: a variable, or a property of a value.
fn assignable(t: &E) -> bool {
    match t {
        E::Var { .. } => true,
        E::Get { o, opt, chain, .. } => !matches!(**o, E::Super) && !opt && !chain,
        _ => false,
    }
}

/// The names a statement list declares in the scope it runs in, as the loader counts them.
pub(crate) fn body_names(body: &[S], out: &mut Vec<Str>) {
    for s in body {
        match s {
            S::Let { pat, .. } => pat_names(pat, out),
            S::Label { body, .. } => body_names(body, out),
            _ => {}
        }
    }
}

pub(crate) fn pat_names(p: &Pat, out: &mut Vec<Str>) {
    match p {
        Pat::Id { n, .. } => out.push(n.clone()),
        Pat::Obj { props, rest, rp } => {
            for pp in props.iter() {
                pat_names(&pp.pat, out);
            }
            out.extend(rest.iter().cloned());
            if let Some(p) = rp {
                pat_names(p, out);
            }
        }
        Pat::Arr { items, rest, rp } => {
            for item in items.iter().flatten() {
                pat_names(&item.pat, out);
            }
            out.extend(rest.iter().cloned());
            if let Some(p) = rp {
                pat_names(p, out);
            }
        }
        Pat::Target { .. } => {}
    }
}

/// Whether a statement leaves itself with a `break` or a `continue` (one not taken by a loop, a `switch` or a label
/// inside it). Such a statement cannot run on its own as a closure: the jump belongs to the machine around it.
fn escapes(s: &S) -> bool {
    fn walk(s: &S, loops: u32, switches: u32, labels: &mut Vec<String>) -> bool {
        let list = |body: &[S], loops: u32, switches: u32, labels: &mut Vec<String>| {
            body.iter().any(|s| walk(s, loops, switches, labels))
        };
        match s {
            S::Break { label: None } => loops == 0 && switches == 0,
            S::Continue { label: None } => loops == 0,
            S::Break { label: Some(l) } | S::Continue { label: Some(l) } => !labels.contains(l),
            S::If { t, e, .. } => list(t, loops, switches, labels) || list(e, loops, switches, labels),
            S::Block { body, .. } => list(body, loops, switches, labels),
            S::For { init, body, .. } => list(init, loops, switches, labels) || list(body, loops + 1, switches, labels),
            S::While { body, .. } | S::Do { body, .. } | S::ForOf { body, .. } | S::ForIn { body, .. } => {
                list(body, loops + 1, switches, labels)
            }
            S::Try { body, handler, fin, .. } => {
                list(body, loops, switches, labels)
                    || handler.as_deref().is_some_and(|h| list(h, loops, switches, labels))
                    || fin.as_deref().is_some_and(|f| list(f, loops, switches, labels))
            }
            S::Switch { cases, .. } => cases.iter().any(|c| list(&c.body, loops, switches + 1, labels)),
            S::Label { label, body } => {
                labels.push(label.clone());
                let out = list(body, loops, switches, labels);
                labels.pop();
                out
            }
            S::Let { .. } | S::Ret { .. } | S::Expr { .. } | S::Throw { .. } => false,
        }
    }
    walk(s, 0, 0, &mut Vec::new())
}

/// Collects the names inside functions and classes written in a body: every name they read or declare.
struct Inner<'a>(&'a mut HashSet<Str>);

impl Inner<'_> {
    fn stmts(&mut self, body: &[S]) {
        visit_stmts(body, &mut |node| match node {
            Node::Func(f) => func_names(f, self.0),
            Node::Class(c) => class_names(c, self.0),
            Node::Name(_) => {}
        });
    }

    fn pat(&mut self, p: &Pat) {
        visit_pat(p, &mut |node| match node {
            Node::Func(f) => func_names(f, self.0),
            Node::Class(c) => class_names(c, self.0),
            Node::Name(_) => {}
        });
    }

    fn expr(&mut self, e: &E) {
        visit_expr(e, &mut |node| match node {
            Node::Func(f) => func_names(f, self.0),
            Node::Class(c) => class_names(c, self.0),
            Node::Name(_) => {}
        });
    }
}

/// Collects every name a part reads or declares, those of the functions and classes inside it included.
struct Names<'a>(&'a mut HashSet<Str>);

impl Names<'_> {
    fn each(out: &mut HashSet<Str>) -> impl FnMut(Node<'_>) + '_ {
        move |node| match node {
            Node::Func(f) => func_names(f, out),
            Node::Class(c) => class_names(c, out),
            Node::Name(n) => {
                out.insert(n.clone());
            }
        }
    }

    fn stmt(&mut self, s: &S) {
        visit_stmts(std::slice::from_ref(s), &mut Self::each(self.0));
    }

    fn expr(&mut self, e: &E) {
        visit_expr(e, &mut Self::each(self.0));
    }

    fn pat(&mut self, p: &Pat) {
        visit_pat(p, &mut Self::each(self.0));
    }
}

/// Every name a function reads or declares: from its text in the program file when it has one (without parsing
/// it), from its nodes otherwise.
pub(crate) fn func_names(f: &Func, out: &mut HashSet<Str>) {
    let [params, body] = f.texts();
    match params {
        Some(text) => scan_names(&text, out),
        None => {
            for p in f.params() {
                visit_pat(&p.pat, &mut Names::each(out));
                if let Some(d) = &p.def {
                    visit_expr(d, &mut Names::each(out));
                }
            }
        }
    }
    match body {
        Some(text) => scan_names(&text, out),
        None => visit_stmts(f.body_unlaid(), &mut Names::each(out)),
    }
}

fn class_names(c: &Cls, out: &mut HashSet<Str>) {
    if let Some(n) = &c.self_name {
        out.insert(n.clone());
    }
    let mut each = Names::each(out);
    if let Some(e) = &c.ext {
        visit_expr(e, &mut each);
    }
    for d in c.decorators.iter() {
        visit_expr(d, &mut each);
    }
    for m in c.member_decorators.iter() {
        for d in m.ds.iter() {
            visit_expr(d, &mut each);
        }
    }
    for f in c.fields.iter().chain(c.static_fields.iter()) {
        if let Some(v) = &f.v {
            visit_expr(v, &mut each);
        }
        if let Some(b) = &f.block {
            visit_stmts(b, &mut each);
        }
    }
    for m in c.computed.iter() {
        visit_expr(&m.key, &mut each);
        each(Node::Func(&m.f));
    }
    if let Some(f) = &c.ctor {
        each(Node::Func(f));
    }
    for f in c
        .methods
        .values()
        .chain(c.getters.values())
        .chain(c.setters.values())
        .chain(c.statics.values())
        .chain(c.static_getters.values())
        .chain(c.static_setters.values())
    {
        each(Node::Func(f));
    }
}

/// The names in a function's program text: the values of its `n`, `rest` and `selfName` keys, the only keys a
/// variable is written under (more than that is harmless: an extra name only stays in the scope).
fn scan_names(text: &[u8], out: &mut HashSet<Str>) {
    let mut i = 0;
    let string_end = |mut j: usize| -> usize {
        while j < text.len() && text[j] != b'"' {
            j += if text[j] == b'\\' { 2 } else { 1 };
        }
        j.min(text.len())
    };
    while i < text.len() {
        if text[i] != b'"' {
            i += 1;
            continue;
        }
        let start = i + 1;
        let end = string_end(start);
        let key = &text[start..end];
        i = end + 1;
        let mut j = i;
        while j < text.len() && text[j].is_ascii_whitespace() {
            j += 1;
        }
        if text.get(j) != Some(&b':') || !matches!(key, b"n" | b"rest" | b"selfName") {
            continue;
        }
        j += 1;
        while j < text.len() && text[j].is_ascii_whitespace() {
            j += 1;
        }
        if text.get(j) != Some(&b'"') {
            continue;
        }
        let vstart = j + 1;
        let vend = string_end(vstart);
        let raw = &text[vstart..vend];
        let name: Option<String> = if raw.contains(&b'\\') {
            serde_json::from_slice(&text[j..(vend + 1).min(text.len())]).ok()
        } else {
            std::str::from_utf8(raw).ok().map(str::to_string)
        };
        if let Some(n) = name {
            out.insert(Str::from(n));
        }
        i = vend + 1;
    }
}

/// What a walk over a body meets: a name, a function or a class (whose insides it does not walk).
enum Node<'a> {
    Name(&'a Str),
    Func(&'a Func),
    Class(&'a Cls),
}

fn visit_stmts(body: &[S], f: &mut dyn FnMut(Node<'_>)) {
    for s in body {
        match s {
            S::Let { pat, v } => {
                visit_pat(pat, f);
                visit_expr(v, f);
            }
            S::Ret { v } | S::Expr { v } | S::Throw { v } => visit_expr(v, f),
            S::If { c, t, e, .. } => {
                visit_expr(c, f);
                visit_stmts(t, f);
                visit_stmts(e, f);
            }
            S::Block { body, .. } | S::Label { body, .. } => visit_stmts(body, f),
            S::ForOf { pat, of, body, .. } | S::ForIn { pat, of, body, .. } => {
                visit_pat(pat, f);
                visit_expr(of, f);
                visit_stmts(body, f);
            }
            S::For {
                init, c, step, body, ..
            } => {
                visit_stmts(init, f);
                visit_expr(c, f);
                visit_expr(step, f);
                visit_stmts(body, f);
            }
            S::While { c, body, .. } | S::Do { c, body, .. } => {
                visit_expr(c, f);
                visit_stmts(body, f);
            }
            S::Break { .. } | S::Continue { .. } => {}
            S::Try {
                body,
                param,
                handler,
                fin,
                ..
            } => {
                visit_stmts(body, f);
                if let Some(p) = param {
                    visit_pat(p, f);
                }
                if let Some(h) = handler {
                    visit_stmts(h, f);
                }
                if let Some(x) = fin {
                    visit_stmts(x, f);
                }
            }
            S::Switch { v, cases, .. } => {
                visit_expr(v, f);
                for c in cases.iter() {
                    if let Some(t) = &c.test {
                        visit_expr(t, f);
                    }
                    visit_stmts(&c.body, f);
                }
            }
        }
    }
}

fn visit_pat(p: &Pat, f: &mut dyn FnMut(Node<'_>)) {
    match p {
        Pat::Id { n, .. } => f(Node::Name(n)),
        Pat::Obj { props, rest, rp } => {
            for pp in props.iter() {
                if let Some(k) = &pp.computed {
                    visit_expr(k, f);
                }
                visit_pat(&pp.pat, f);
                if let Some(d) = &pp.def {
                    visit_expr(d, f);
                }
            }
            if let Some(r) = rest {
                f(Node::Name(r));
            }
            if let Some(p) = rp {
                visit_pat(p, f);
            }
        }
        Pat::Arr { items, rest, rp } => {
            for item in items.iter().flatten() {
                visit_pat(&item.pat, f);
                if let Some(d) = &item.def {
                    visit_expr(d, f);
                }
            }
            if let Some(r) = rest {
                f(Node::Name(r));
            }
            if let Some(p) = rp {
                visit_pat(p, f);
            }
        }
        Pat::Target { t } => visit_expr(t, f),
    }
}

fn visit_expr(e: &E, f: &mut dyn FnMut(Node<'_>)) {
    let list = |items: &[E], f: &mut dyn FnMut(Node<'_>)| {
        for x in items {
            visit_expr(x, f);
        }
    };
    match e {
        E::Lit(_)
        | E::Undef
        | E::Untranslated { .. }
        | E::This
        | E::Super
        | E::Global { .. }
        | E::Host { .. }
        | E::React { .. }
        | E::Ref { .. }
        | E::Regex(_)
        | E::BigInt { .. }
        | E::Ns { .. } => {}
        E::Var { n, .. } => f(Node::Name(n)),
        E::Get { o, p, .. } => {
            visit_expr(o, f);
            visit_expr(p, f);
        }
        E::Call { f: callee, a, .. } | E::New { f: callee, a } => {
            visit_expr(callee, f);
            list(a, f);
        }
        E::SuperCall { a } => list(a, f),
        E::Cond { c, t, e } => {
            visit_expr(c, f);
            visit_expr(t, f);
            visit_expr(e, f);
        }
        E::Un { a, .. } => visit_expr(a, f),
        E::Update { t, .. } | E::Delete { t } => visit_expr(t, f),
        E::Seq { items } | E::Arr { items } | E::Chain { items, .. } => list(items, f),
        E::Assign { t, v, .. } => {
            visit_expr(t, f);
            visit_expr(v, f);
        }
        E::Logic { a, b, .. } | E::Bin { a, b, .. } => {
            visit_expr(a, f);
            visit_expr(b, f);
        }
        E::Obj { props } => list(props, f),
        E::Prop { key, v } => {
            visit_expr(key, f);
            visit_expr(v, f);
        }
        E::Getter { key, func } | E::Setter { key, func } => {
            visit_expr(key, f);
            f(Node::Func(func));
        }
        E::Spread { v } | E::Await { v } => visit_expr(v, f),
        E::Yield { v, .. } => {
            if let Some(v) = v {
                visit_expr(v, f);
            }
        }
        E::Fn { func } => f(Node::Func(func)),
        E::Class { cls } => f(Node::Class(cls)),
        E::El(el) => {
            visit_expr(&el.ty, f);
            list(&el.props, f);
            list(&el.children, f);
        }
        E::Tpl { parts } => {
            for p in parts.iter() {
                if let TplPart::Expr(x) = p {
                    visit_expr(x, f);
                }
            }
        }
        E::Import { a, ns } => {
            list(a, f);
            if let Some(ns) = ns {
                visit_expr(ns, f);
            }
        }
        E::Pattern { pat } => visit_pat(pat, f),
    }
}
