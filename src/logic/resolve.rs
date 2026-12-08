//! Works out, once when a program is loaded, which names each scope declares and where every variable reference
//! points: so many scopes up, in which slot. A render then reads a variable by position instead of searching the
//! scopes by name, and a block that declares nothing makes no scope at all.
//!
//! The interpreter makes a scope at exactly the places walked here: a function call, a block, a loop iteration,
//! a `for` head, a `catch`, a `switch`, a class's static block. Whatever is not laid out (or is laid out wrongly)
//! falls back to the lookup by name, which the interpreter checks before trusting a position.

use std::rc::Rc;

use super::ir::{Cls, Func, Global, Lay, Param, Pat, Program, TplPart, E, S};
use super::lazy::Context;
use super::value::{Layout, Resolved};

/// Lays out one declaration, when it is first used (`LazyGlobal::get`).
pub fn global(p: &Program, g: &Global) {
    let mut r = Resolver {
        stack: Vec::new(),
        index: p.global_index.clone(),
        context: None,
    };
    if let Some(e) = &g.init {
        r.expr(e);
    }
    if let Some(f) = &g.func {
        r.func(f);
    }
    if let Some(c) = &g.cls {
        r.class(c);
    }
}

/// Lays out what a program runs besides its declarations: module namespaces, inits and effects.
pub fn program(p: &Program) {
    let mut r = Resolver {
        stack: Vec::new(),
        index: p.global_index.clone(),
        context: None,
    };
    for exports in p.modules.values() {
        for e in exports.values() {
            r.expr(e);
        }
    }
}

/// Lays out the expressions of a module's `inits` or `effects`, when they are first used.
pub fn exprs(p: &Program, list: &[E]) {
    let mut r = Resolver {
        stack: Vec::new(),
        index: p.global_index.clone(),
        context: None,
    };
    for e in list {
        r.expr(e);
    }
}

struct Resolver {
    index: Rc<std::collections::HashMap<Rc<str>, usize>>,
    /// The layouts of the scopes around the code being walked, outermost first; only those that declare names,
    /// because only those become scopes.
    stack: Vec<Rc<Layout>>,
    /// The scopes as they are now, for the functions found here (shared by those in the same scopes); `None` when
    /// they have changed since it was made.
    context: Option<Rc<Context>>,
}

/// Lays out a function when it is first used: its parameters and body, inside the scopes it was found in.
pub fn func(f: &Func, params: &[Param], body: &[S], context: Option<Rc<Context>>) {
    let (stack, index) = match context {
        Some(c) => (c.stack.clone(), c.index.clone()),
        None => (Vec::new(), Rc::default()),
    };
    let mut r = Resolver {
        stack,
        index,
        context: None,
    };
    r.func_now(f, params, body);
}

fn add(out: &mut Vec<Rc<str>>, n: &Rc<str>) {
    if !out.iter().any(|m| m == n) {
        out.push(n.clone());
    }
}

/// The names a pattern declares.
fn pat_names(p: &Pat, out: &mut Vec<Rc<str>>) {
    match p {
        Pat::Id { n, .. } => add(out, n),
        Pat::Obj { props, rest, rp } => {
            for pp in props {
                pat_names(&pp.pat, out);
            }
            if let Some(r) = rest {
                add(out, r);
            }
            if let Some(p) = rp {
                pat_names(p, out);
            }
        }
        Pat::Arr { items, rest, rp } => {
            for item in items.iter().flatten() {
                pat_names(&item.pat, out);
            }
            if let Some(r) = rest {
                add(out, r);
            }
            if let Some(p) = rp {
                pat_names(p, out);
            }
        }
        Pat::Target { .. } => {}
    }
}

/// The names a statement list declares in the scope it runs in (a labelled body runs in the same scope).
fn body_names(body: &[S], out: &mut Vec<Rc<str>>) {
    for s in body {
        match s {
            S::Let { pat, .. } => pat_names(pat, out),
            S::Label { body, .. } => body_names(body, out),
            _ => {}
        }
    }
}

impl Resolver {
    /// Lays out a scope and walks what runs in it.
    fn scope(&mut self, lay: &Lay, names: Vec<Rc<str>>, walk: impl FnOnce(&mut Self)) {
        let layout = Rc::new(Layout {
            names: names.into_boxed_slice(),
        });
        let _ = lay.set(layout.clone());
        let pushed = !layout.names.is_empty();
        if pushed {
            self.stack.push(layout);
            self.context = None;
        }
        walk(self);
        if pushed {
            self.stack.pop();
            self.context = None;
        }
    }

    fn block(&mut self, body: &[S], lay: &Lay) {
        let mut names = Vec::new();
        body_names(body, &mut names);
        self.scope(lay, names, |r| r.stmts(body));
    }

    fn resolve(&self, n: &str, cell: &std::cell::OnceCell<Resolved>) {
        for (hops, layout) in self.stack.iter().rev().enumerate() {
            if let Some(slot) = layout.slot_of(n) {
                let _ = cell.set(Resolved {
                    hops: hops as u32,
                    slot: slot as u32,
                    layout: layout.clone(),
                });
                return;
            }
        }
    }

    /// A function found while walking: it is laid out when it is first used, in the scopes it is in now.
    fn func(&mut self, f: &Func) {
        let context = self
            .context
            .get_or_insert_with(|| {
                Rc::new(Context {
                    stack: self.stack.clone(),
                    index: self.index.clone(),
                })
            })
            .clone();
        f.set_context(Some(context));
    }

    fn func_now(&mut self, f: &Func, params: &[Param], body: &[S]) {
        let mut names = Vec::new();
        if f.args {
            names.push(Rc::from("arguments"));
        }
        for p in params {
            pat_names(&p.pat, &mut names);
        }
        body_names(body, &mut names);
        self.scope(&f.layout, names, |r| {
            for p in params {
                r.pat(&p.pat);
                if let Some(d) = &p.def {
                    r.expr(d);
                }
            }
            r.stmts(body);
        });
    }

    fn class(&mut self, c: &Cls) {
        if let Some(e) = &c.ext {
            self.expr(e);
        }
        for d in &c.decorators {
            self.expr(d);
        }
        for m in &c.member_decorators {
            for d in &m.ds {
                self.expr(d);
            }
        }
        for f in c.fields.iter().chain(c.static_fields.iter()) {
            if let Some(v) = &f.v {
                self.expr(v);
            }
            if let Some(block) = &f.block {
                self.block(block, &f.layout);
            }
        }
        if let Some(ctor) = &c.ctor {
            self.func(ctor);
        }
        for m in c.computed.iter() {
            self.expr(&m.key);
            self.func(&m.f);
        }
        for f in c.methods.values().chain(c.getters.values()).chain(c.setters.values()) {
            self.func(f);
        }
        for f in c
            .statics
            .values()
            .chain(c.static_getters.values())
            .chain(c.static_setters.values())
        {
            self.func(f);
        }
    }

    fn pat(&mut self, p: &Pat) {
        match p {
            Pat::Id { n, r } => self.resolve(n, r),
            Pat::Obj { props, rp, .. } => {
                for pp in props {
                    if let Some(k) = &pp.computed {
                        self.expr(k);
                    }
                    self.pat(&pp.pat);
                    if let Some(d) = &pp.def {
                        self.expr(d);
                    }
                }
                if let Some(p) = rp {
                    self.pat(p);
                }
            }
            Pat::Arr { items, rp, .. } => {
                for item in items.iter().flatten() {
                    self.pat(&item.pat);
                    if let Some(d) = &item.def {
                        self.expr(d);
                    }
                }
                if let Some(p) = rp {
                    self.pat(p);
                }
            }
            Pat::Target { t } => self.expr(t),
        }
    }

    fn stmts(&mut self, body: &[S]) {
        for s in body {
            self.stmt(s);
        }
    }

    fn stmt(&mut self, s: &S) {
        match s {
            S::Let { pat, v } => {
                self.expr(v);
                self.pat(pat);
            }
            S::Ret { v } | S::Expr { v } | S::Throw { v } => self.expr(v),
            S::If { c, t, e, lt, le } => {
                self.expr(c);
                self.block(t, lt);
                self.block(e, le);
            }
            S::Block { body, l } => self.block(body, l),
            S::ForOf { pat, of, body, l, .. } | S::ForIn { pat, of, body, l } => {
                self.expr(of);
                let mut names = Vec::new();
                pat_names(pat, &mut names);
                body_names(body, &mut names);
                self.scope(l, names, |r| {
                    r.pat(pat);
                    r.stmts(body);
                });
            }
            S::For {
                init,
                c,
                step,
                body,
                lo,
                lb,
            } => {
                let mut names = Vec::new();
                body_names(init, &mut names);
                self.scope(lo, names, |r| {
                    r.stmts(init);
                    r.expr(c);
                    r.expr(step);
                    r.block(body, lb);
                });
            }
            S::While { c, body, l } | S::Do { c, body, l } => {
                self.expr(c);
                self.block(body, l);
            }
            S::Break { .. } | S::Continue { .. } => {}
            S::Try {
                body,
                param,
                handler,
                fin,
                lb,
                lc,
                lf,
            } => {
                self.block(body, lb);
                let mut names = Vec::new();
                if let Some(p) = param {
                    pat_names(p, &mut names);
                }
                if let Some(h) = handler {
                    body_names(h, &mut names);
                }
                self.scope(lc, names, |r| {
                    if let Some(p) = param {
                        r.pat(p);
                    }
                    if let Some(h) = handler {
                        r.stmts(h);
                    }
                });
                if let Some(f) = fin {
                    self.block(f, lf);
                }
            }
            S::Switch { v, cases, l } => {
                self.expr(v);
                let mut names = Vec::new();
                for c in cases {
                    body_names(&c.body, &mut names);
                }
                self.scope(l, names, |r| {
                    for c in cases {
                        if let Some(t) = &c.test {
                            r.expr(t);
                        }
                        r.stmts(&c.body);
                    }
                });
            }
            S::Label { body, .. } => self.stmts(body),
        }
    }

    fn exprs(&mut self, list: &[E]) {
        for e in list {
            self.expr(e);
        }
    }

    fn expr(&mut self, e: &E) {
        match e {
            E::Lit { .. }
            | E::Undef
            | E::Untranslated { .. }
            | E::This
            | E::Super
            | E::Global { .. }
            | E::Host { .. }
            | E::React { .. }
            | E::BigInt { .. }
            | E::Regex { .. }
            | E::Ns { .. } => {}
            E::Var { n, r } => self.resolve(n, r),
            E::Ref { id, g } => {
                if let Some(&i) = self.index.get(&**id) {
                    let _ = g.set(i);
                }
            }
            E::Get { o, p, .. } => {
                self.expr(o);
                self.expr(p);
            }
            E::Call { f, a, .. } | E::New { f, a } => {
                self.expr(f);
                self.exprs(a);
            }
            E::SuperCall { a } => self.exprs(a),
            E::Cond { c, t, e } => {
                self.expr(c);
                self.expr(t);
                self.expr(e);
            }
            E::Un { a, .. } => self.expr(a),
            E::Update { t, .. } | E::Delete { t } => self.expr(t),
            E::Seq { items } | E::Arr { items } | E::Chain { items, .. } => self.exprs(items),
            E::Assign { t, v, .. } => {
                self.expr(t);
                self.expr(v);
            }
            E::Logic { a, b, .. } | E::Bin { a, b, .. } => {
                self.expr(a);
                self.expr(b);
            }
            E::Obj { props } => self.exprs(props),
            E::Prop { key, v } => {
                self.expr(key);
                self.expr(v);
            }
            E::Getter { key, func } | E::Setter { key, func } => {
                self.expr(key);
                self.func(func);
            }
            E::Spread { v } | E::Await { v } => self.expr(v),
            E::Yield { v, .. } => {
                if let Some(v) = v {
                    self.expr(v);
                }
            }
            E::Fn { func } => self.func(func),
            E::Class { cls } => self.class(cls),
            E::El { ty, props, children } => {
                self.expr(ty);
                self.exprs(props);
                self.exprs(children);
            }
            E::Tpl { parts } => {
                for p in parts {
                    if let TplPart::Expr(e) = p {
                        self.expr(e);
                    }
                }
            }
            E::Import { a, ns } => {
                self.exprs(a);
                if let Some(ns) = ns {
                    self.expr(ns);
                }
            }
            E::Pattern { pat } => self.pat(pat),
        }
    }
}
