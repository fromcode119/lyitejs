//! Works out, once when a program is loaded, which names each scope declares and where every variable reference
//! points: so many scopes up, in which slot. A render then reads a variable by position instead of searching the
//! scopes by name, and a block that declares nothing makes no scope at all.
//!
//! The interpreter makes a scope at exactly the places walked here: a function call, a block, a loop iteration,
//! a `for` head, a `catch`, a `switch`, a class's static block. Whatever is not laid out (or is laid out wrongly)
//! falls back to the lookup by name, which the interpreter checks before trusting a position.

thread_local! {
    /// Whether functions seen are collected to be laid out by a deep read.
    pub(crate) static DEEP: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// The functions seen during a deep read, to be laid out.
    pub(crate) static SEEN: std::cell::RefCell<Vec<*const Func>> = const { std::cell::RefCell::new(Vec::new()) };
}

use super::sealed::Shared;
use crate::logic::jstr::Str;
use std::rc::Rc;

use super::ir::{Cls, Func, Global, Lay, Pat, Program, Read, TplPart, E, S};
use super::lazy::Context;
use super::value::{Layout, Resolved};

/// Lays out one declaration, when it is first used (`LazyGlobal::get`).
pub fn global(p: &Program, g: &Global) {
    let mut r = Resolver::new(Vec::new(), p.places());
    if let Some(e) = &*g.init.borrow() {
        r.expr(e);
    }
    if let Some(f) = &g.func {
        r.func(f);
    }
    if let Some(c) = &g.cls {
        r.class(c);
    }
}

/// Lays out the expressions of a module's `inits` or `effects`, when they are first used.
pub fn exprs(p: &Program, list: &[E]) {
    let mut r = Resolver::new(Vec::new(), p.places());
    for e in list {
        r.expr(e);
    }
}

struct Resolver {
    index: Rc<super::image::Places>,
    /// The layouts of the scopes around the code being walked, outermost first; only those that declare names,
    /// because only those become scopes.
    stack: Vec<Shared<Layout>>,
    /// The scopes as they are now, for the functions found here (shared by those in the same scopes); `None` when
    /// they have changed since it was made.
    context: Option<Rc<Context>>,
    /// The names of the function being laid out that live in registers of the register machine, each with the
    /// number of layouts on the stack when it was declared and its register (see `vm`).
    regs: Vec<(usize, Str, u32)>,
    /// The function being laid out, when the register machine runs it.
    vm: Option<Walk>,
}

/// Laying out a function the register machine runs.
struct Walk {
    /// The function's plan; it lives in the function, which outlives the walk.
    plan: *const crate::logic::vm::Plan,
    /// The next register for a name.
    next: u32,
    /// How deep the walk is inside parts left to the compiled closures, whose names stay in scopes.
    inside: u32,
}

impl Walk {
    fn plan(&self) -> &crate::logic::vm::Plan {
        // SAFETY: the plan is boxed in the function being laid out, which outlives the walk (see `func_now`).
        unsafe { &*self.plan }
    }
}

/// Lays out a function when it is first used: its parameters and body, inside the scopes it was found in.
pub fn func(f: &Func, read: &Read, context: Option<Rc<Context>>) {
    let (stack, index) = match context {
        Some(c) => (c.stack.clone(), c.index.clone()),
        None => (Vec::new(), Rc::default()),
    };
    let mut r = Resolver::new(stack, index);
    r.func_now(f, read);
}

fn add(out: &mut Vec<Str>, n: &Str) {
    if !out.iter().any(|m| m == n) {
        out.push(n.clone());
    }
}

/// The names a pattern declares.
fn pat_names(p: &Pat, out: &mut Vec<Str>) {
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
fn body_names(body: &[S], out: &mut Vec<Str>) {
    for s in body {
        match s {
            S::Let { pat, .. } => pat_names(pat, out),
            S::Label { body, .. } => body_names(body, out),
            _ => {}
        }
    }
}

impl Resolver {
    fn new(stack: Vec<Shared<Layout>>, index: Rc<super::image::Places>) -> Resolver {
        Resolver {
            stack,
            index,
            context: None,
            regs: Vec::new(),
            vm: None,
        }
    }

    /// Lays out a scope and walks what runs in it. In a function the register machine runs, the names nothing else
    /// can see go to registers instead (`fixed` gives some of them theirs), and the scope keeps the rest.
    fn scope_with(&mut self, lay: &Lay, names: Vec<Str>, fixed: &[(Str, u32)], walk: impl FnOnce(&mut Self)) {
        let mut regs = Vec::new();
        let names = match &mut self.vm {
            Some(w) if w.inside == 0 => {
                let plan = w.plan;
                // SAFETY: as in `Walk::plan`.
                let captured = unsafe { &(*plan).captured };
                let mut kept = Vec::new();
                for n in names {
                    if captured.contains(&n) {
                        kept.push(n);
                    } else if let Some((_, r)) = fixed.iter().rev().find(|(f, _)| *f == n) {
                        regs.push((n, *r));
                    } else {
                        regs.push((n, w.next));
                        w.next += 1;
                    }
                }
                kept
            }
            _ => names,
        };
        let layout = Shared::new_kept(Layout {
            names: names.into_boxed_slice(),
        });
        let _ = lay.set(layout.clone());
        let pushed = !layout.names.is_empty();
        if pushed {
            self.stack.push(layout);
            self.context = None;
        }
        let depth = self.stack.len();
        let count = regs.len();
        self.regs.extend(regs.into_iter().map(|(n, r)| (depth, n, r)));
        walk(self);
        self.regs.truncate(self.regs.len() - count);
        if pushed {
            self.stack.pop();
            self.context = None;
        }
    }

    fn scope(&mut self, lay: &Lay, names: Vec<Str>, walk: impl FnOnce(&mut Self)) {
        self.scope_with(lay, names, &[], walk)
    }

    /// Walks a node, counting whether it is a part the register machine leaves to the compiled closures.
    fn part<T>(&mut self, node: &T, walk: impl FnOnce(&mut Self)) {
        let left = self.vm.as_ref().is_some_and(|w| w.plan().falls_back(node));
        if left {
            self.vm.as_mut().unwrap().inside += 1;
        }
        walk(self);
        if left {
            self.vm.as_mut().unwrap().inside -= 1;
        }
    }

    fn block(&mut self, body: &[S], lay: &Lay) {
        let mut names = Vec::new();
        body_names(body, &mut names);
        self.scope(lay, names, |r| r.stmts(body));
    }

    fn resolve(&self, n: &str, cell: &std::cell::OnceCell<Resolved>) {
        // A register declared inside the layout at `i` hides the names of that layout and the ones outside it.
        let mut k = self.regs.len();
        let register = |k: &mut usize, above: usize| -> Option<u32> {
            while *k > 0 && self.regs[*k - 1].0 > above {
                *k -= 1;
                if &*self.regs[*k].1 == n {
                    return Some(self.regs[*k].2);
                }
            }
            None
        };
        for (hops, layout) in self.stack.iter().rev().enumerate() {
            let i = self.stack.len() - 1 - hops;
            if let Some(reg) = register(&mut k, i) {
                let _ = cell.set(Resolved::register(reg));
                return;
            }
            if let Some(slot) = layout.slot_of(n) {
                let _ = cell.set(Resolved {
                    hops: hops as u32,
                    slot: slot as u32,
                    layout: layout.clone(),
                });
                return;
            }
        }
        if let Some(reg) = register(&mut k, 0).or_else(|| {
            // Registers declared with no layout under them at all.
            self.regs[..k].iter().rev().find(|(_, m, _)| &**m == n).map(|r| r.2)
        }) {
            let _ = cell.set(Resolved::register(reg));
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
        if DEEP.with(|d| d.get()) {
            // Laid out once the scopes around it are, by whoever asked for the deep read.
            SEEN.with(|s| s.borrow_mut().push(f as *const Func));
        }
    }

    fn func_now(&mut self, f: &Func, read: &Read) {
        let (params, body) = (&*read.params, &*read.body);
        let mut names = Vec::new();
        if f.args {
            names.push(Str::from("arguments"));
        }
        for p in params {
            pat_names(&p.pat, &mut names);
        }
        body_names(body, &mut names);
        // The register machine gets each argument in the register of its place; a plain parameter is that register.
        let mut fixed = Vec::new();
        if let Some(plan) = crate::logic::vm::plan(f, params, body) {
            let _ = read.vm.set(Box::new(plan));
            let plan: *const crate::logic::vm::Plan = &**read.vm.get().unwrap();
            for (i, p) in params.iter().enumerate() {
                if let Pat::Id { n, .. } = &p.pat {
                    fixed.push((n.clone(), i as u32));
                }
            }
            self.vm = Some(Walk {
                plan,
                next: params.len() as u32,
                inside: 0,
            });
        }
        self.scope_with(&read.layout, names, &fixed, |r| {
            for p in params {
                r.pat(&p.pat);
                if let Some(d) = &p.def {
                    r.expr(d);
                }
            }
            r.stmts(body);
        });
        if let Some(w) = self.vm.take() {
            w.plan().named.set(w.next);
        }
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
            ctor.no_vm.set(true);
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
        self.part(p, |r| r.pat_in(p));
    }

    fn pat_in(&mut self, p: &Pat) {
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
        self.part(s, |r| r.stmt_in(s));
    }

    fn stmt_in(&mut self, s: &S) {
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
        if self.vm.is_some() {
            self.part(e, |r| r.expr_in(e));
        } else {
            self.expr_in(e);
        }
    }

    fn expr_in(&mut self, e: &E) {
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
            | E::Regex(_)
            | E::Ns { .. } => {}
            E::Var { n, r } => self.resolve(n, r),
            E::Ref { id, g } => {
                if let Some(i) = self.index.global(id) {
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
            E::El(el) => {
                self.expr(&el.ty);
                self.exprs(&el.props);
                self.exprs(&el.children);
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
