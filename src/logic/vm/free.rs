//! The names a function reads from the scopes around it: its free names.
//!
//! A name a function written inside another can see has to stay in the scope the outer function makes, where the
//! inner one finds it; any other name can live in a register. A name the inner function declares for itself is not
//! free, nor one a block inside it declares for the statements of that block: scopes are walked as the loader lays
//! them out (`resolve`), so what is left over is exactly what the inner function looks for outside itself.

use crate::logic::jstr::Str;
use std::collections::HashSet;

use super::super::ir::{Cls, Func, Param, Pat, E, S};
use super::plan::{body_names, pat_names, visit_expr, visit_pat, Node};

/// The names `f` reads or assigns that it does not declare, those of the functions and classes inside it included.
pub(crate) fn free_names(f: &Func, out: &mut HashSet<Str>) {
    f.look(|params, body| {
        let mut w = Walk {
            scopes: Vec::new(),
            out,
        };
        let mut own = Vec::new();
        if f.args {
            own.push(Str::from("arguments"));
        }
        for p in params {
            pat_names(&p.pat, &mut own);
        }
        body_names(body, &mut own);
        w.scopes.push(own.into_iter().collect());
        w.params(params);
        w.stmts(body);
    });
}

/// The names a class reads from outside: the same for its parts. Its own name is conservatively left in.
pub(crate) fn class_free_names(c: &Cls, out: &mut HashSet<Str>) {
    let mut w = Walk {
        scopes: Vec::new(),
        out,
    };
    if let Some(n) = &c.self_name {
        w.out.insert(n.clone());
    }
    let mut each = |node: Node<'_>| w.node(node);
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
    for f in c.fields.iter().chain(c.static_fields.iter()) {
        if let Some(b) = &f.block {
            w.block(b);
        }
    }
}

struct Walk<'a> {
    /// The names declared by the scopes around what is being walked, innermost last.
    scopes: Vec<HashSet<Str>>,
    out: &'a mut HashSet<Str>,
}

impl Walk<'_> {
    fn name(&mut self, n: &Str) {
        if !self.scopes.iter().any(|s| s.contains(n)) {
            self.out.insert(n.clone());
        }
    }

    fn node(&mut self, node: Node<'_>) {
        match node {
            Node::Name(n) => self.name(n),
            Node::Func(f) => {
                let mut inner = HashSet::new();
                free_names(f, &mut inner);
                for n in inner {
                    self.name(&n);
                }
            }
            Node::Class(c) => {
                let mut inner = HashSet::new();
                class_free_names(c, &mut inner);
                for n in inner {
                    self.name(&n);
                }
            }
        }
    }

    fn expr(&mut self, e: &E) {
        visit_expr(e, &mut |n| self.node(n));
    }

    fn pat(&mut self, p: &Pat) {
        visit_pat(p, &mut |n| self.node(n));
    }

    fn params(&mut self, params: &[Param]) {
        for p in params {
            self.pat(&p.pat);
            if let Some(d) = &p.def {
                self.expr(d);
            }
        }
    }

    /// Walks `body` in a scope of its own that declares what it declares.
    fn block(&mut self, body: &[S]) {
        let mut names = Vec::new();
        body_names(body, &mut names);
        self.scopes.push(names.into_iter().collect());
        self.stmts(body);
        self.scopes.pop();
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
            S::If { c, t, e, .. } => {
                self.expr(c);
                self.block(t);
                self.block(e);
            }
            S::Block { body, .. } => self.block(body),
            S::ForOf { pat, of, body, .. } | S::ForIn { pat, of, body, .. } => {
                self.expr(of);
                let mut names = Vec::new();
                pat_names(pat, &mut names);
                body_names(body, &mut names);
                self.scopes.push(names.into_iter().collect());
                self.pat(pat);
                self.stmts(body);
                self.scopes.pop();
            }
            S::For {
                init, c, step, body, ..
            } => {
                let mut names = Vec::new();
                body_names(init, &mut names);
                self.scopes.push(names.into_iter().collect());
                self.stmts(init);
                self.expr(c);
                self.expr(step);
                self.block(body);
                self.scopes.pop();
            }
            S::While { c, body, .. } | S::Do { c, body, .. } => {
                self.expr(c);
                self.block(body);
            }
            S::Break { .. } | S::Continue { .. } => {}
            S::Try {
                body,
                param,
                handler,
                fin,
                ..
            } => {
                self.block(body);
                let mut names = Vec::new();
                if let Some(p) = param {
                    pat_names(p, &mut names);
                }
                if let Some(h) = handler {
                    body_names(h, &mut names);
                }
                self.scopes.push(names.into_iter().collect());
                if let Some(p) = param {
                    self.pat(p);
                }
                if let Some(h) = handler {
                    self.stmts(h);
                }
                self.scopes.pop();
                if let Some(f) = fin {
                    self.block(f);
                }
            }
            S::Switch { v, cases, .. } => {
                self.expr(v);
                let mut names = Vec::new();
                for c in cases.iter() {
                    body_names(&c.body, &mut names);
                }
                self.scopes.push(names.into_iter().collect());
                for c in cases.iter() {
                    if let Some(t) = &c.test {
                        self.expr(t);
                    }
                    self.stmts(&c.body);
                }
                self.scopes.pop();
            }
            S::Label { body, .. } => self.stmts(body),
        }
    }
}
