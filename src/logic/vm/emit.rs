//! A function's body made into instructions, in the order and with the effects the compiled closures have.

use crate::logic::jstr::Str;
use std::cell::OnceCell;

use super::{Code, KeyCache, Method, Plan, Reg, I, K, NONE};
use crate::logic::compile::{self, keep, NativeSite, StaticSite};
use crate::logic::ir::{Func, Lit, Op, OpCode, Pat, TplPart, E, S};
use crate::logic::value::{PropCache, Resolved, V};

pub(super) fn code(func: &Func, plan: &Plan) -> Code {
    let params = func.params();
    let body = func.body();
    let named = (plan.named.get() as usize).max(params.len());
    let mut e = Emitter {
        plan,
        ins: Vec::new(),
        k: Vec::new(),
        top: named as u32,
        max: named as u32,
        declared: vec![false; named],
        labels: Vec::new(),
        loops: Vec::new(),
    };
    let rest = params.last().is_some_and(|p| p.rest);
    for (i, p) in params.iter().enumerate() {
        let r = i as Reg;
        if let Some(d) = &p.def {
            let given = e.label();
            e.ins.push(I::JmpDef(r, given as u32));
            e.expr(d, r);
            e.place(given);
        }
        if e.plan.falls_back(&p.pat) {
            let k = e.k(K::Bind(compile::pattern(&p.pat, true)));
            e.ins.push(I::Bind(k, r));
            continue;
        }
        match &p.pat {
            Pat::Id { r: res, .. } => match res.get().and_then(Resolved::reg) {
                Some(x) => e.declared[x as usize] = true,
                None => {
                    let k = e.k(K::Decl(keep(&p.pat)));
                    e.ins.push(I::Decl(k, r));
                }
            },
            pat => {
                let k = e.k(K::Bind(compile::pattern(pat, true)));
                e.ins.push(I::Bind(k, r));
            }
        }
    }
    e.block(body);
    e.ins.push(I::RetUndef);
    e.patch();
    Code {
        ins: e.ins.into_boxed_slice(),
        k: e.k.into_boxed_slice(),
        regs: e.max,
        params: (params.len() - rest as usize) as u32,
        rest: rest.then(|| params.len() as u32 - 1),
        layout: func.layout().get().filter(|l| !l.names.is_empty()).cloned(),
        spare: std::cell::Cell::new(None),
    }
}

struct Emitter<'p> {
    plan: &'p Plan,
    ins: Vec<I>,
    k: Vec<K>,
    /// The first register no value is being kept in.
    top: u32,
    max: u32,
    /// Whether the declaration of each named register has been made yet, in the order of the code.
    declared: Vec<bool>,
    /// Where each label is, once placed.
    labels: Vec<u32>,
    /// The labels a `break` and a `continue` go to, innermost loop last.
    loops: Vec<(usize, usize)>,
}

/// The registers of the names a pattern binds.
fn collect_regs(p: &Pat, out: &mut Vec<u32>) {
    match p {
        Pat::Id { r, .. } => out.extend(r.get().and_then(Resolved::reg)),
        Pat::Obj { props, .. } => props.iter().for_each(|x| collect_regs(&x.pat, out)),
        Pat::Arr { items, .. } => items.iter().flatten().for_each(|i| collect_regs(&i.pat, out)),
        Pat::Target { .. } => {}
    }
}

/// How a property place names its property: a key written in the code, or one in a register.
enum Member {
    Name(u32),
    Index(Reg),
}

/// The names a pattern binds, with their registers.
fn pat_ids<'a>(p: &'a Pat, out: &mut Vec<(&'a Str, u32)>) {
    match p {
        Pat::Id { n, r } => out.extend(r.get().and_then(Resolved::reg).map(|x| (n, x))),
        Pat::Obj { props, .. } => props.iter().for_each(|x| pat_ids(&x.pat, out)),
        Pat::Arr { items, .. } => items.iter().flatten().for_each(|i| pat_ids(&i.pat, out)),
        Pat::Target { .. } => {}
    }
}

/// A property name written in the code.
fn literal_key(p: &E) -> Option<&Str> {
    match p {
        E::Lit(Lit::Prim(V::Str(s))) => Some(s),
        _ => None,
    }
}

/// The register of a name kept in one.
fn reg_of(e: &E) -> Option<u32> {
    match e {
        E::Var { r, .. } => r.get().and_then(Resolved::reg),
        _ => None,
    }
}

/// Whether evaluating `e` into a register writes it before it is done: `a || b` writes `a` there first.
fn early(e: &E) -> bool {
    match e {
        E::Logic { .. } => true,
        E::Chain { op, .. } => matches!(op.code, OpCode::And | OpCode::Or | OpCode::Nullish),
        E::Assign { op, .. } => matches!(&**op, "&&=" | "||=" | "??="),
        E::Cond { t, e, .. } => early(t) || early(e),
        E::Seq { items } => items.last().is_some_and(early),
        _ => false,
    }
}

/// Whether evaluating `e` may assign the register `reg`.
fn writes(e: &E, reg: u32) -> bool {
    let any = |list: &[E]| list.iter().any(|x| writes(x, reg));
    match e {
        E::Assign { t, v, .. } => reg_of(t) == Some(reg) || writes(t, reg) || writes(v, reg),
        E::Update { t, .. } => reg_of(t) == Some(reg),
        E::Get { o, p, .. } => writes(o, reg) || writes(p, reg),
        E::Call { f, a, .. } | E::New { f, a } => writes(f, reg) || any(a),
        E::SuperCall { a } => any(a),
        E::Cond { c, t, e } => writes(c, reg) || writes(t, reg) || writes(e, reg),
        E::Un { a, .. } | E::Spread { v: a } | E::Await { v: a } | E::Delete { t: a } => writes(a, reg),
        E::Seq { items } | E::Arr { items } | E::Chain { items, .. } | E::Obj { props: items } => any(items),
        E::Logic { a, b, .. } | E::Bin { a, b, .. } => writes(a, reg) || writes(b, reg),
        E::Prop { key, v } => writes(key, reg) || writes(v, reg),
        E::Tpl { parts } => parts.iter().any(|p| matches!(p, TplPart::Expr(x) if writes(x, reg))),
        E::Yield { v, .. } => v.as_deref().is_some_and(|v| writes(v, reg)),
        E::El(el) => writes(&el.ty, reg) || any(&el.props) || any(&el.children),
        _ => false,
    }
}

impl Emitter<'_> {
    fn k(&mut self, k: K) -> u32 {
        self.k.push(k);
        (self.k.len() - 1) as u32
    }

    fn tmp(&mut self) -> Reg {
        let r = self.top;
        self.top += 1;
        self.max = self.max.max(self.top);
        Reg::try_from(r).expect("a function with more than 65535 registers")
    }

    /// `n` registers in a row.
    fn tmps(&mut self, n: usize) -> Reg {
        let r = self.top;
        self.top += n as u32;
        self.max = self.max.max(self.top);
        Reg::try_from(r).expect("a function with more than 65535 registers")
    }

    fn label(&mut self) -> usize {
        self.labels.push(NONE);
        self.labels.len() - 1
    }

    fn place(&mut self, l: usize) {
        self.labels[l] = self.ins.len() as u32;
    }

    /// Turns the labels the jumps name into the places of their instructions.
    fn patch(&mut self) {
        let labels = std::mem::take(&mut self.labels);
        let at = |l: &mut u32| {
            if *l != NONE {
                *l = labels[*l as usize];
            }
        };
        for k in self.k.iter_mut() {
            if let K::Try(g) = k {
                if let Some((l, _)) = &mut g.catch {
                    at(l);
                }
                if let Some(l) = &mut g.fin {
                    at(l);
                }
                at(&mut g.after);
            }
        }
        for i in self.ins.iter_mut() {
            match i {
                I::Jmp(l)
                | I::JmpT(_, l)
                | I::JmpF(_, l)
                | I::JmpEq(_, _, l)
                | I::JmpNe(_, _, l)
                | I::JmpEqK(_, _, l)
                | I::JmpNeK(_, _, l)
                | I::JmpNullish(_, l)
                | I::JmpNotNullish(_, l)
                | I::JmpDef(_, l)
                | I::ForInNext(_, _, l)
                | I::ForOfNext(_, l)
                | I::Lookup { exit: l, .. }
                | I::LookupIdx { exit: l, .. } => at(l),
                _ => {}
            }
        }
    }

    fn declared(&self, reg: u32) -> bool {
        self.declared.get(reg as usize).copied().unwrap_or(true)
    }

    fn name(&mut self, n: &Str) -> u32 {
        self.k(K::Name(keep(n)))
    }

    fn key(&mut self, name: &Str) -> u32 {
        self.k(K::Key(Box::new(KeyCache {
            name: name.clone(),
            cache: PropCache::new(name),
        })))
    }

    // ---- statements ------------------------------------------------------------------------------------------

    /// A block: the functions it declares first, as the compiled closures hoist them, then its statements.
    fn block(&mut self, body: &[S]) {
        for s in body {
            if let S::Let {
                pat: pat @ Pat::Id { r, .. },
                v: E::Fn { func },
            } = s
            {
                if func.arrow || self.plan.falls_back(s) {
                    continue;
                }
                let f = self.k(K::Func(keep(func)));
                match r.get().and_then(Resolved::reg) {
                    Some(x) => {
                        self.ins.push(I::Closure(x as Reg, f));
                        self.declared[x as usize] = true;
                    }
                    None => {
                        let t = self.tmp();
                        self.ins.push(I::Closure(t, f));
                        let d = self.k(K::Decl(keep(pat)));
                        self.ins.push(I::Decl(d, t));
                        self.top -= 1;
                    }
                }
            }
        }
        for s in body {
            let mark = self.top;
            self.stmt(s);
            self.top = mark;
        }
    }

    fn stmt(&mut self, s: &S) {
        if self.plan.falls_back(s) {
            let k = self.k(K::St(compile::statement(s)));
            self.ins.push(I::St(k));
            return;
        }
        match s {
            S::Let {
                pat: Pat::Id { .. },
                v: E::Fn { func },
            } if !func.arrow => {}
            S::Let { pat, v } => {
                if self.plan.falls_back(pat) {
                    let t = self.tmp();
                    self.expr(v, t);
                    let k = self.k(K::Bind(compile::pattern(pat, true)));
                    self.ins.push(I::Bind(k, t));
                    return;
                }
                let Pat::Id { r, .. } = pat else {
                    let t = self.tmp();
                    self.expr(v, t);
                    let k = self.k(K::Pat(keep(pat)));
                    self.ins.push(I::BindRegs(k, t));
                    self.declare(pat);
                    return;
                };
                match r.get().and_then(Resolved::reg) {
                    Some(x) => {
                        self.write_local(v, x as Reg);
                        self.declared[x as usize] = true;
                    }
                    None => {
                        let t = self.tmp();
                        self.expr(v, t);
                        let k = self.k(K::Decl(keep(pat)));
                        self.ins.push(I::Decl(k, t));
                    }
                }
            }
            S::Ret { v } => {
                let r = self.operand(v, &[]);
                self.ins.push(I::Ret(r));
            }
            S::Expr { v } => {
                // What `x += v` gives is not used, and a second register holding it would keep `x`'s string from being
                // added to in place.
                let t = match v {
                    E::Assign { op, t, .. } if op.bin == OpCode::Add => reg_of(t).filter(|&r| self.declared(r)),
                    _ => None,
                };
                let t = t.map_or_else(|| self.tmp(), |r| r as Reg);
                self.expr(v, t);
            }
            S::Throw { v } => {
                let t = self.tmp();
                self.expr(v, t);
                self.ins.push(I::Throw(t));
            }
            S::If { c, t, e, .. } => {
                let otherwise = self.label();
                self.jump_false(c, otherwise);
                self.block(t);
                if e.is_empty() {
                    self.place(otherwise);
                } else {
                    let end = self.label();
                    self.ins.push(I::Jmp(end as u32));
                    self.place(otherwise);
                    self.block(e);
                    self.place(end);
                }
            }
            S::Block { body, .. } => self.block(body),
            S::For {
                init, c, step, body, ..
            } => {
                for s in init.iter() {
                    let mark = self.top;
                    self.stmt(s);
                    self.top = mark;
                }
                let (start, next, exit) = (self.label(), self.label(), self.label());
                self.place(start);
                self.jump_false(c, exit);
                self.loops.push((exit, next));
                self.block(body);
                self.loops.pop();
                self.place(next);
                let t = self.tmp();
                self.expr(step, t);
                self.top -= 1;
                self.ins.push(I::Jmp(start as u32));
                self.place(exit);
            }
            S::While { c, body, .. } => {
                let (start, exit) = (self.label(), self.label());
                self.place(start);
                self.jump_false(c, exit);
                self.loops.push((exit, start));
                self.block(body);
                self.loops.pop();
                self.ins.push(I::Jmp(start as u32));
                self.place(exit);
            }
            S::Do { c, body, .. } => {
                let (start, next, exit) = (self.label(), self.label(), self.label());
                self.place(start);
                self.loops.push((exit, next));
                self.block(body);
                self.loops.pop();
                self.place(next);
                self.jump_true(c, start);
                self.place(exit);
            }
            S::ForOf { pat, of, body, .. } => {
                let target = self.tmp();
                self.expr(of, target);
                self.ins.push(I::ForOfInit(target));
                let (next, brk, done) = (self.label(), self.label(), self.label());
                self.place(next);
                let var = self.loop_var(pat);
                self.ins.push(I::ForOfNext(var, done as u32));
                self.bind_loop_var(pat, var);
                self.loops.push((brk, next));
                self.block(body);
                self.loops.pop();
                self.ins.push(I::Jmp(next as u32));
                self.place(brk);
                self.ins.push(I::ForOfEnd);
                self.place(done);
            }
            S::Try {
                body,
                param,
                handler,
                fin,
                ..
            } => {
                let g = self.k(K::Try(super::Guard {
                    catch: None,
                    fin: None,
                    after: 0,
                }));
                self.ins.push(I::Try(g));
                self.block(body);
                self.ins.push(I::TryEnd);
                let catch = handler.as_deref().map(|h| {
                    let at = self.label();
                    self.place(at);
                    let into = param.as_deref().map(|p| {
                        let Pat::Id { r, .. } = p else {
                            unreachable!("a parameter the plan keeps")
                        };
                        let reg = r
                            .get()
                            .and_then(Resolved::reg)
                            .expect("a parameter the plan keeps in a register");
                        self.declared[reg as usize] = true;
                        reg as Reg
                    });
                    self.block(h);
                    self.ins.push(I::CatchEnd);
                    (at as u32, into)
                });
                let fin = fin.as_deref().map(|f| {
                    let at = self.label();
                    self.place(at);
                    self.block(f);
                    self.ins.push(I::FinallyEnd);
                    at as u32
                });
                let after = self.label();
                self.place(after);
                self.k[g as usize] = K::Try(super::Guard {
                    catch,
                    fin,
                    after: after as u32,
                });
            }
            S::ForIn { pat, of, body, .. } => {
                let base = self.tmps(3);
                let target = self.tmp();
                self.expr(of, target);
                self.ins.push(I::ForInInit(base, target));
                let (next, exit) = (self.label(), self.label());
                self.place(next);
                let var = self.loop_var(pat);
                self.ins.push(I::ForInNext(var, base, exit as u32));
                self.bind_loop_var(pat, var);
                self.loops.push((exit, next));
                self.block(body);
                self.loops.pop();
                self.ins.push(I::Jmp(next as u32));
                self.place(exit);
            }
            S::Switch { v, cases, .. } => {
                let value = self.tmp();
                self.expr(v, value);
                let end = self.label();
                let bodies: Vec<usize> = cases.iter().map(|_| self.label()).collect();
                for (c, body) in cases.iter().zip(&bodies) {
                    if let Some(t) = &c.test {
                        let mark = self.top;
                        let r = self.operand(t, &[]);
                        let same = self.tmp();
                        self.ins.push(I::StrictEq(same, value, r));
                        self.ins.push(I::JmpT(same, *body as u32));
                        self.top = mark;
                    }
                }
                let default = cases.iter().position(|c| c.test.is_none()).map_or(end, |i| bodies[i]);
                self.ins.push(I::Jmp(default as u32));
                // A `continue` goes on with the loop around the switch.
                let next = self.loops.last().map_or(end, |l| l.1);
                self.loops.push((end, next));
                for (c, body) in cases.iter().zip(&bodies) {
                    self.place(*body);
                    self.block(&c.body);
                }
                self.loops.pop();
                self.place(end);
            }
            S::Break { .. } => {
                let (exit, _) = *self.loops.last().expect("a break inside a loop");
                self.ins.push(I::Jmp(exit as u32));
            }
            S::Continue { .. } => {
                let (_, next) = *self.loops.last().expect("a continue inside a loop");
                self.ins.push(I::Jmp(next as u32));
            }
            _ => unreachable!("a statement the plan keeps"),
        }
    }

    /// The register a loop's next value goes to: a name's own, or a new one for a pattern to bind from.
    fn loop_var(&mut self, pat: &Pat) -> Reg {
        match pat {
            Pat::Id { r, .. } => r
                .get()
                .and_then(Resolved::reg)
                .expect("a loop variable the plan keeps in a register") as Reg,
            _ => self.tmp(),
        }
    }

    /// What a loop does with the value in `var` once it is there: the name takes it, or the pattern binds from it.
    fn bind_loop_var(&mut self, pat: &Pat, var: Reg) {
        if matches!(pat, Pat::Id { .. }) {
            self.declared[var as usize] = true;
        } else {
            let k = self.k(K::Pat(keep(pat)));
            self.ins.push(I::BindRegs(k, var));
            self.declare(pat);
        }
    }

    /// Notes that the names of a pattern have their values.
    fn declare(&mut self, pat: &Pat) {
        let mut names = Vec::new();
        collect_regs(pat, &mut names);
        for x in names {
            self.declared[x as usize] = true;
        }
    }

    /// Jumps to `l` when `c` is falsy.
    fn jump_false(&mut self, c: &E, l: usize) {
        if !self.plan.falls_back(c) {
            match c {
                E::Un { op, a } if op.code == OpCode::Not => return self.jump_true(a, l),
                E::Logic { op, a, b } if op.code == OpCode::And => {
                    self.jump_false(a, l);
                    return self.jump_false(b, l);
                }
                E::Logic { op, a, b } if op.code == OpCode::Or => {
                    let yes = self.label();
                    self.jump_true(a, yes);
                    self.jump_false(b, l);
                    return self.place(yes);
                }
                E::Bin { op, a, b } if matches!(op.code, OpCode::StrictEq | OpCode::StrictNe) => {
                    return self.jump_strict(op.code == OpCode::StrictNe, a, b, l);
                }
                _ => {}
            }
        }
        let mark = self.top;
        let r = self.operand(c, &[]);
        self.ins.push(I::JmpF(r, l as u32));
        self.top = mark;
    }

    /// Jumps to `l` when `a === b` is `equal`. A literal on either side is compared from the constants.
    fn jump_strict(&mut self, jump_if_equal: bool, a: &E, b: &E, l: usize) {
        let mark = self.top;
        let literal = |e: &E| match e {
            E::Lit(Lit::Prim(v)) => Some(v.clone()),
            _ => None,
        };
        // A literal has no effects, so it may be taken first.
        let (a, b) = match (literal(a), literal(b)) {
            (Some(_), None) => (b, a),
            _ => (a, b),
        };
        let ins = match literal(b) {
            Some(v) => {
                let ra = self.operand(a, &[]);
                let k = self.k(K::Val(v));
                if jump_if_equal {
                    I::JmpEqK(ra, k, l as u32)
                } else {
                    I::JmpNeK(ra, k, l as u32)
                }
            }
            None => {
                let ra = self.operand(a, &[b]);
                let rb = self.operand(b, &[]);
                if jump_if_equal {
                    I::JmpEq(ra, rb, l as u32)
                } else {
                    I::JmpNe(ra, rb, l as u32)
                }
            }
        };
        self.ins.push(ins);
        self.top = mark;
    }

    /// Jumps to `l` when `c` is truthy.
    fn jump_true(&mut self, c: &E, l: usize) {
        if !self.plan.falls_back(c) {
            match c {
                E::Un { op, a } if op.code == OpCode::Not => return self.jump_false(a, l),
                E::Logic { op, a, b } if op.code == OpCode::Or => {
                    self.jump_true(a, l);
                    return self.jump_true(b, l);
                }
                E::Logic { op, a, b } if op.code == OpCode::And => {
                    let no = self.label();
                    self.jump_false(a, no);
                    self.jump_true(b, l);
                    return self.place(no);
                }
                E::Bin { op, a, b } if matches!(op.code, OpCode::StrictEq | OpCode::StrictNe) => {
                    return self.jump_strict(op.code == OpCode::StrictEq, a, b, l);
                }
                _ => {}
            }
        }
        let mark = self.top;
        let r = self.operand(c, &[]);
        self.ins.push(I::JmpT(r, l as u32));
        self.top = mark;
    }

    // ---- expressions -----------------------------------------------------------------------------------------

    /// A value written into the register of a name: through another register when the expression would write
    /// there before it is done.
    fn write_local(&mut self, v: &E, x: Reg) {
        if early(v) && !self.plan.falls_back(v) {
            let t = self.tmp();
            self.expr(v, t);
            self.ins.push(I::Move(x, t));
            self.top -= 1;
        } else {
            self.expr(v, x);
        }
    }

    /// The register `e`'s value is in: a name's own when nothing in `after` (evaluated before the value is used)
    /// can assign it, a new one otherwise.
    fn operand(&mut self, e: &E, after: &[&E]) -> Reg {
        if !self.plan.falls_back(e) {
            if let Some(x) = reg_of(e) {
                if self.declared(x) && !after.iter().any(|a| writes(a, x)) {
                    return x as Reg;
                }
            }
        }
        let t = self.tmp();
        self.expr(e, t);
        t
    }

    /// The arguments of a call, in registers in a row.
    fn args(&mut self, a: &[E]) -> (Reg, u16) {
        let start = self.tmps(a.len());
        for (i, x) in a.iter().enumerate() {
            let mark = self.top;
            self.expr(x, start + i as Reg);
            self.top = mark;
        }
        (start, a.len() as u16)
    }

    /// The arguments of a call with a spread among them, gathered into an array in a register.
    fn spread_list(&mut self, a: &[E]) -> Reg {
        let list = self.tmp();
        self.ins.push(I::NewArr(list));
        for x in a {
            let mark = self.top;
            let v = self.tmp();
            match x {
                E::Spread { v: inner } => {
                    self.expr(inner, v);
                    self.ins.push(I::SpreadArr(list, v));
                }
                x => {
                    self.expr(x, v);
                    self.ins.push(I::Push(list, v));
                }
            }
            self.top = mark;
        }
        list
    }

    fn fallback(&mut self, e: &E, dst: Reg) {
        let k = self.k(K::Ex(compile::expr(e)));
        self.ins.push(I::Ex(dst, k));
    }

    fn expr(&mut self, e: &E, dst: Reg) {
        if self.plan.falls_back(e) {
            return self.fallback(e, dst);
        }
        let mark = self.top;
        self.expr_in(e, dst);
        self.top = mark;
    }

    fn expr_in(&mut self, e: &E, dst: Reg) {
        match e {
            E::Lit(Lit::Prim(v)) => {
                let k = self.k(K::Val(v.clone()));
                self.ins.push(I::Val(dst, k));
            }
            E::Undef => self.ins.push(I::Undef(dst)),
            E::This => self.ins.push(I::This(dst)),
            E::Var { n, r } => match r.get() {
                Some(x) => match x.reg() {
                    Some(reg) if self.declared(reg) => {
                        if reg as Reg != dst {
                            self.ins.push(I::Move(dst, reg as Reg));
                        }
                    }
                    Some(_) => {
                        let k = self.name(n);
                        self.ins.push(I::Tdz(k));
                    }
                    None => {
                        let k = self.k(K::Var(keep(e), keep(n), keep(x)));
                        self.ins.push(I::Var(dst, k));
                    }
                },
                None => self.fallback(e, dst),
            },
            E::Ref { id, g } => {
                let k = self.k(K::Ref(keep(g), keep(&**id)));
                self.ins.push(I::Ref(dst, k));
            }
            E::Global { n } => {
                let k = self.name(n);
                self.ins.push(I::Global(dst, k));
            }
            E::Host { n } => {
                let k = self.name(n);
                self.ins.push(I::Host(dst, k));
            }
            E::React { n } => {
                let k = self.name(n);
                self.ins.push(I::React(dst, k));
            }
            E::Get {
                o,
                p,
                opt: false,
                chain: false,
            } => {
                let b = self.operand(o, &[p]);
                match literal_key(p) {
                    Some(name) => {
                        let k = self.key(name);
                        self.ins.push(I::Get(dst, b, k));
                    }
                    None => {
                        let key = self.operand(p, &[]);
                        self.ins.push(I::GetIdx(dst, b, key));
                    }
                }
            }
            E::Get { .. } => self.chain_top(e, dst),
            E::Call {
                f,
                a,
                opt: false,
                chain: false,
            } => match &**f {
                E::Get {
                    o,
                    p,
                    opt: false,
                    chain: false,
                } if literal_key(p).is_some() => {
                    let after: Vec<&E> = a.iter().collect();
                    let b = self.operand(o, &after);
                    let f = self.tmp();
                    let site = self.method(literal_key(p).unwrap(), o);
                    self.ins.push(I::Lookup {
                        f,
                        obj: b,
                        site,
                        exit: NONE,
                    });
                    if a.iter().any(|x| matches!(x, E::Spread { .. })) {
                        let list = self.spread_list(a);
                        self.ins.push(I::CallA {
                            dst,
                            f,
                            obj: b,
                            list,
                            method: true,
                        });
                        return;
                    }
                    let (args, n) = self.args(a);
                    self.ins.push(I::CallM {
                        dst,
                        f,
                        obj: b,
                        args,
                        n,
                    });
                }
                E::Get { .. } | E::Call { .. } => self.chain_top(e, dst),
                callee => {
                    let fr = self.tmp();
                    self.expr(callee, fr);
                    let node = self.k(K::Node(keep(callee)));
                    self.ins.push(I::CheckFn(fr, node));
                    if a.iter().any(|x| matches!(x, E::Spread { .. })) {
                        let list = self.spread_list(a);
                        self.ins.push(I::CallA {
                            dst,
                            f: fr,
                            obj: fr,
                            list,
                            method: false,
                        });
                        return;
                    }
                    let (args, n) = self.args(a);
                    self.ins.push(I::Call { dst, f: fr, args, n });
                }
            },
            E::Call { .. } => self.chain_top(e, dst),
            E::New { f, a } => {
                let fr = self.tmp();
                self.expr(f, fr);
                let node = self.k(K::Node(keep(&**f)));
                self.ins.push(I::CheckCtor(fr, node));
                if a.iter().any(|x| matches!(x, E::Spread { .. })) {
                    let list = self.spread_list(a);
                    self.ins.push(I::NewA { dst, f: fr, list });
                    return;
                }
                let (args, n) = self.args(a);
                self.ins.push(I::New { dst, f: fr, args, n });
            }
            E::Cond { c, t, e } => {
                let (otherwise, end) = (self.label(), self.label());
                self.jump_false(c, otherwise);
                self.expr(t, dst);
                self.ins.push(I::Jmp(end as u32));
                self.place(otherwise);
                self.expr(e, dst);
                self.place(end);
            }
            E::Un { op, a } => match &**op {
                "typeof" => self.type_of(a, dst),
                "void" => {
                    let t = self.tmp();
                    self.expr(a, t);
                    self.ins.push(I::Undef(dst));
                }
                _ => {
                    let r = self.operand(a, &[]);
                    self.ins.push(match &**op {
                        "!" => I::Not(dst, r),
                        "-" => I::Neg(dst, r),
                        "+" => I::Plus(dst, r),
                        _ => I::BitNot(dst, r),
                    });
                }
            },
            E::Update { op, prefix, t } => {
                let inc = op.code == OpCode::Inc;
                if matches!(&**t, E::Get { .. }) {
                    // The place is worked out once: read, stepped, and written back.
                    let (b, m) = self.member(t, &[]);
                    let c = self.tmp();
                    self.read_member(c, b, &m);
                    self.ins.push(I::Step(dst, c, inc, *prefix));
                    self.write_member(b, &m, c);
                    return;
                }
                let E::Var { n, r } = &**t else {
                    unreachable!("an update the plan keeps")
                };
                match r.get() {
                    Some(x) => match x.reg() {
                        Some(reg) if self.declared(reg) => self.ins.push(I::Step(dst, reg as Reg, inc, *prefix)),
                        Some(_) => {
                            let k = self.name(n);
                            self.ins.push(I::Tdz(k));
                        }
                        None => {
                            let var = self.k(K::Var(keep(&**t), keep(n), keep(x)));
                            let node = self.k(K::Node(keep(e)));
                            self.ins.push(I::StepVar(dst, var, inc, *prefix, node));
                        }
                    },
                    None => self.fallback(e, dst),
                }
            }
            E::Seq { items } => {
                if let Some((last, first)) = items.split_last() {
                    for x in first {
                        let t = self.tmp();
                        self.expr(x, t);
                        self.top -= 1;
                    }
                    self.expr(last, dst);
                } else {
                    self.ins.push(I::Undef(dst));
                }
            }
            E::Logic { op, a, b } => {
                self.expr(a, dst);
                let end = self.label();
                self.ins.push(match op.code {
                    OpCode::And => I::JmpF(dst, end as u32),
                    OpCode::Or => I::JmpT(dst, end as u32),
                    _ => I::JmpNotNullish(dst, end as u32),
                });
                self.expr(b, dst);
                self.place(end);
            }
            E::Chain { op, items } => {
                let Some((first, rest)) = items.split_first() else {
                    self.ins.push(I::Undef(dst));
                    return;
                };
                self.expr(first, dst);
                let end = self.label();
                let bin = self.k(K::BinOp(op.code, keep(&**op)));
                for x in rest {
                    match op.code {
                        OpCode::And => self.ins.push(I::JmpF(dst, end as u32)),
                        OpCode::Or => self.ins.push(I::JmpT(dst, end as u32)),
                        OpCode::Nullish => self.ins.push(I::JmpNotNullish(dst, end as u32)),
                        _ => {
                            let r = self.tmp();
                            self.expr(x, r);
                            self.ins.push(I::Bin(dst, dst, r, bin));
                            self.top -= 1;
                            continue;
                        }
                    }
                    self.expr(x, dst);
                }
                self.place(end);
            }
            E::Bin { op, a, b }
                if matches!(op.code, OpCode::StrictEq | OpCode::StrictNe) && matches!(&**b, E::Lit(Lit::Prim(_))) =>
            {
                let E::Lit(Lit::Prim(v)) = &**b else { unreachable!() };
                let ra = self.operand(a, &[]);
                let k = self.k(K::Val(v.clone()));
                self.ins.push(if op.code == OpCode::StrictEq {
                    I::StrictEqK(dst, ra, k)
                } else {
                    I::StrictNeK(dst, ra, k)
                });
            }
            E::Bin { op, a, b } => {
                let ra = self.operand(a, &[b]);
                let rb = self.operand(b, &[]);
                let k = self.k(K::BinOp(op.code, keep(&**op)));
                self.ins.push(match op.code {
                    OpCode::StrictEq => I::StrictEq(dst, ra, rb),
                    OpCode::StrictNe => I::StrictNe(dst, ra, rb),
                    OpCode::Add => I::Add(dst, ra, rb, k),
                    OpCode::Sub => I::Sub(dst, ra, rb, k),
                    OpCode::Lt => I::Lt(dst, ra, rb, k),
                    OpCode::Gt => I::Gt(dst, ra, rb, k),
                    OpCode::Le => I::Le(dst, ra, rb, k),
                    OpCode::Ge => I::Ge(dst, ra, rb, k),
                    _ => I::Bin(dst, ra, rb, k),
                });
            }
            E::Assign { op, t, v } => self.assign(op, t, v, dst),
            E::Arr { items } if items.iter().any(|x| matches!(x, E::Spread { .. })) => {
                let list = self.spread_list(items);
                self.ins.push(I::Move(dst, list));
            }
            E::El(el) => {
                let ty = self.tmp();
                self.expr(&el.ty, ty);
                // The props object and the key, in two registers in a row.
                let props = self.tmps(2);
                self.ins.push(I::ElInit(props, props + 1));
                for item in el.props.iter() {
                    let mark = self.top;
                    match item {
                        E::Prop { key, v } => match literal_key(key) {
                            Some(name) => {
                                let value = self.tmp();
                                self.expr(v, value);
                                let k = self.key(name);
                                self.ins.push(I::ElProp(props, props + 1, k, value));
                            }
                            None => {
                                let name = self.tmp();
                                self.expr(key, name);
                                let value = self.tmp();
                                self.expr(v, value);
                                self.ins.push(I::ElPropIdx(props, props + 1, name, value));
                            }
                        },
                        E::Spread { v } => {
                            let value = self.tmp();
                            self.expr(v, value);
                            self.ins.push(I::ElSpread(props, props + 1, value));
                        }
                        _ => unreachable!("an attribute the plan keeps"),
                    }
                    self.top = mark;
                }
                if el.children.iter().any(|x| matches!(x, E::Spread { .. })) {
                    let args = self.spread_list(&el.children);
                    self.ins.push(I::ElMake {
                        dst,
                        ty,
                        props,
                        args,
                        n: 0,
                        list: true,
                    });
                } else {
                    let (args, n) = self.args(&el.children);
                    self.ins.push(I::ElMake {
                        dst,
                        ty,
                        props,
                        args,
                        n,
                        list: false,
                    });
                }
            }
            E::Delete { t } => match &**t {
                E::Get { o, p, .. } => {
                    let b = self.operand(o, &[p]);
                    let key = self.operand(p, &[]);
                    self.ins.push(I::Delete(dst, b, key));
                }
                _ => {
                    let k = self.k(K::Val(V::Bool(true)));
                    self.ins.push(I::Val(dst, k));
                }
            },
            E::Arr { items } => {
                let (start, n) = self.args(items);
                self.ins.push(I::Arr(dst, start, n));
            }
            E::Obj { props } => self.object(props, dst),
            E::Fn { func } => {
                let k = self.k(K::Func(keep(func)));
                self.ins.push(I::Closure(dst, k));
            }
            E::Tpl { parts } => {
                let values: Vec<&E> = parts
                    .iter()
                    .filter_map(|p| match p {
                        TplPart::Expr(x) => Some(x),
                        TplPart::Text(_) => None,
                    })
                    .collect();
                let start = self.tmps(values.len());
                for (i, x) in values.iter().enumerate() {
                    let mark = self.top;
                    self.expr(x, start + i as Reg);
                    self.top = mark;
                }
                let text = parts
                    .iter()
                    .map(|p| match p {
                        TplPart::Text(t) => t.len(),
                        TplPart::Expr(_) => 0,
                    })
                    .sum();
                let shape = parts
                    .iter()
                    .map(|p| match p {
                        TplPart::Text(t) => Some(keep(t.as_str())),
                        TplPart::Expr(_) => None,
                    })
                    .collect();
                let k = self.k(K::Tpl(shape, text));
                self.ins.push(I::Tpl(dst, k, start));
            }
            _ => self.fallback(e, dst),
        }
    }

    fn method(&mut self, key: &Str, obj: &E) -> u32 {
        self.k(K::Method(Box::new(Method {
            key: key.clone(),
            cache: PropCache::new(key),
            site: NativeSite::default(),
            statics: StaticSite::default(),
            obj: keep(obj),
        })))
    }

    fn type_of(&mut self, a: &E, dst: Reg) {
        if let (E::Var { n, r }, false) = (a, self.plan.falls_back(a)) {
            match r.get().and_then(Resolved::reg) {
                Some(reg) if self.declared(reg) => self.ins.push(I::TypeOf(dst, reg as Reg)),
                Some(_) => {
                    let k = self.name(n);
                    self.ins.push(I::Tdz(k));
                }
                None => {
                    let k = self.k(K::TypeName(keep(n), keep(r)));
                    self.ins.push(I::TypeOfVar(dst, k));
                }
            }
            return;
        }
        let r = self.operand(a, &[]);
        self.ins.push(I::TypeOf(dst, r));
    }

    /// An optional chain, or a call the plain call does not make: as `compile::chain` runs it. A link that finds
    /// `null` or `undefined` where `?.` is written makes the whole chain `undefined`.
    fn chain_top(&mut self, e: &E, dst: Reg) {
        let exit = self.label();
        let r = self.link(e, exit);
        if r != dst {
            self.ins.push(I::Move(dst, r));
        }
        let end = self.label();
        self.ins.push(I::Jmp(end as u32));
        self.place(exit);
        self.ins.push(I::Undef(dst));
        self.place(end);
    }

    /// What a link reads from: the link before it, when that is part of the same chain, or any value.
    fn base(&mut self, o: &E, chained: bool, exit: usize, after: &[&E]) -> Reg {
        if chained && matches!(o, E::Get { .. } | E::Call { .. }) && !self.plan.falls_back(o) {
            return self.link(o, exit);
        }
        self.operand(o, after)
    }

    fn link(&mut self, e: &E, exit: usize) -> Reg {
        if self.plan.falls_back(e) {
            let t = self.tmp();
            self.fallback(e, t);
            return t;
        }
        match e {
            E::Get { o, p, opt, chain } => {
                let b = self.base(o, *chain, exit, &[p]);
                if *opt {
                    self.ins.push(I::JmpNullish(b, exit as u32));
                }
                let t = self.tmp();
                match literal_key(p) {
                    Some(name) => {
                        let k = self.key(name);
                        self.ins.push(I::Get(t, b, k));
                    }
                    None => {
                        let key = self.operand(p, &[]);
                        self.ins.push(I::GetIdx(t, b, key));
                    }
                }
                t
            }
            E::Call { f, a, opt, chain } => {
                let t = self.tmp();
                if let E::Get {
                    o,
                    p,
                    opt: gopt,
                    chain: gchain,
                } = &**f
                {
                    let mut after: Vec<&E> = vec![p];
                    after.extend(a.iter());
                    let b = self.base(o, *gchain, exit, &after);
                    if *gopt {
                        self.ins.push(I::JmpNullish(b, exit as u32));
                    }
                    let fr = self.tmp();
                    let to = if *opt { exit as u32 } else { NONE };
                    match literal_key(p) {
                        Some(name) => {
                            let site = self.method(name, o);
                            self.ins.push(I::Lookup {
                                f: fr,
                                obj: b,
                                site,
                                exit: to,
                            });
                        }
                        None => {
                            let after: Vec<&E> = a.iter().collect();
                            let key = self.operand(p, &after);
                            let node = self.k(K::Node(keep(&**o)));
                            self.ins.push(I::LookupIdx {
                                f: fr,
                                obj: b,
                                key,
                                exit: to,
                                node,
                            });
                        }
                    }
                    if a.iter().any(|x| matches!(x, E::Spread { .. })) {
                        let list = self.spread_list(a);
                        self.ins.push(I::CallA {
                            dst: t,
                            f: fr,
                            obj: b,
                            list,
                            method: true,
                        });
                        return t;
                    }
                    let (args, n) = self.args(a);
                    self.ins.push(I::CallM {
                        dst: t,
                        f: fr,
                        obj: b,
                        args,
                        n,
                    });
                    return t;
                }
                let fr = if *chain && matches!(**f, E::Get { .. } | E::Call { .. }) && !self.plan.falls_back(f) {
                    self.link(f, exit)
                } else {
                    let fr = self.tmp();
                    self.expr(f, fr);
                    fr
                };
                if *opt {
                    self.ins.push(I::JmpNullish(fr, exit as u32));
                }
                let node = self.k(K::Node(keep(&**f)));
                self.ins.push(I::CheckFn(fr, node));
                if a.iter().any(|x| matches!(x, E::Spread { .. })) {
                    let list = self.spread_list(a);
                    self.ins.push(I::CallA {
                        dst: t,
                        f: fr,
                        obj: fr,
                        list,
                        method: false,
                    });
                    return t;
                }
                let (args, n) = self.args(a);
                self.ins.push(I::Call { dst: t, f: fr, args, n });
                t
            }
            _ => {
                let t = self.tmp();
                self.expr(e, t);
                t
            }
        }
    }

    fn object(&mut self, props: &[E], dst: Reg) {
        let computed = props
            .iter()
            .any(|p| !matches!(p, E::Prop { key, .. } if literal_key(key).is_some()));
        let mut seen: Vec<&Str> = Vec::new();
        let distinct = props.iter().all(|p| match p {
            E::Prop { key, .. } => literal_key(key).is_some_and(|k| {
                let fresh = !seen.contains(&k);
                seen.push(k);
                fresh
            }),
            _ => false,
        });
        if !computed && distinct {
            let mut keys = Vec::with_capacity(props.len());
            let values: Vec<&E> = props
                .iter()
                .map(|p| match p {
                    E::Prop { key, v } => {
                        keys.push(literal_key(key).expect("a key the plan keeps").clone());
                        &**v
                    }
                    _ => unreachable!("a property the plan keeps"),
                })
                .collect();
            let start = self.tmps(values.len());
            for (i, x) in values.iter().enumerate() {
                let mark = self.top;
                self.expr(x, start + i as Reg);
                self.top = mark;
            }
            let k = self.k(K::Shape(Box::new((keys.into_boxed_slice(), OnceCell::new()))));
            self.ins.push(I::Obj(dst, k, start, values.len() as u16));
            return;
        }
        let o = self.tmp();
        self.ins.push(I::NewObj(o));
        for (i, p) in props.iter().enumerate() {
            let after = props[i + 1..].iter().filter(|p| matches!(p, E::Prop { .. })).count() as u16;
            let v = self.tmp();
            match p {
                E::Prop { key, v: x } => match literal_key(key) {
                    Some(name) => {
                        self.expr(x, v);
                        let k = self.key(name);
                        self.ins.push(I::Put(o, k, v));
                    }
                    None => {
                        let name = v;
                        self.expr(key, name);
                        self.ins.push(I::ToKey(name));
                        let value = self.tmp();
                        self.expr(x, value);
                        self.ins.push(I::PutIdx(o, name, value));
                    }
                },
                E::Getter { key, func } | E::Setter { key, func } => {
                    self.expr(key, v);
                    self.ins.push(I::ToKey(v));
                    let f = self.tmp();
                    let k = self.k(K::Func(keep(func)));
                    self.ins.push(I::Closure(f, k));
                    self.ins.push(I::Accessor(o, v, f, matches!(p, E::Getter { .. })));
                }
                E::Spread { v: x } => {
                    self.expr(x, v);
                    self.ins.push(I::Spread(o, v, after));
                }
                _ => unreachable!("a property the plan keeps"),
            }
            self.top -= 1;
        }
        self.ins.push(I::Move(dst, o));
    }

    /// `o[k] = v`, `o[k] += v`, `o[k] ||= v`: the object and the key are worked out first, once.
    fn assign_member(&mut self, op: &Op, t: &E, v: &E, dst: Reg) {
        let (b, m) = self.member(t, &[v]);
        if op.code == OpCode::Assign {
            let tv = self.tmp();
            self.expr(v, tv);
            self.write_member(b, &m, tv);
            self.ins.push(I::Move(dst, tv));
            return;
        }
        let c = self.tmp();
        self.read_member(c, b, &m);
        if matches!(&**op, "&&=" | "||=" | "??=") {
            let end = self.label();
            self.ins.push(I::Move(dst, c));
            self.ins.push(match &**op {
                "&&=" => I::JmpF(c, end as u32),
                "||=" => I::JmpT(c, end as u32),
                _ => I::JmpNotNullish(c, end as u32),
            });
            let tv = self.tmp();
            self.expr(v, tv);
            self.write_member(b, &m, tv);
            self.ins.push(I::Move(dst, tv));
            self.place(end);
            return;
        }
        let text = &op[..op.len() - 1];
        let k = self.k(K::BinOp(op.bin, keep(text)));
        let rv = self.operand(v, &[]);
        self.ins.push(I::Bin(c, c, rv, k));
        self.write_member(b, &m, c);
        self.ins.push(I::Move(dst, c));
    }

    /// Writes the value in `v` to a place, as `Interp::assign_to` does (a property's object and key evaluated
    /// again).
    fn store(&mut self, t: &E, v: Reg) {
        match t {
            E::Var { r, .. } => match r.get() {
                Some(x) => match x.reg() {
                    Some(reg) => {
                        if self.declared(reg) {
                            if reg as Reg != v {
                                self.ins.push(I::Move(reg as Reg, v));
                            }
                        } else if let E::Var { n, .. } = t {
                            let k = self.name(n);
                            self.ins.push(I::Tdz(k));
                        }
                    }
                    None => {
                        let E::Var { n, .. } = t else { unreachable!() };
                        let k = self.k(K::Var(keep(t), keep(n), keep(x)));
                        self.ins.push(I::SetVar(k, v));
                    }
                },
                None => {
                    let k = self.k(K::Node(keep(t)));
                    self.ins.push(I::AssignTo(k, v));
                }
            },
            E::Get { o, p, .. } => {
                let mark = self.top;
                let b = self.operand(o, &[p]);
                match literal_key(p) {
                    Some(name) => {
                        let k = self.key(name);
                        self.ins.push(I::Set(b, k, v));
                    }
                    None => {
                        let key = self.operand(p, &[]);
                        self.ins.push(I::SetIdx(b, key, v));
                    }
                }
                self.top = mark;
            }
            _ => unreachable!("a place the plan keeps"),
        }
    }

    /// The object and the key of a property place, each worked out once, in registers (or, for a key written in
    /// the code, its place among the constants), with `after` the code that runs before the place is used.
    fn member(&mut self, t: &E, after: &[&E]) -> (Reg, Member) {
        let E::Get { o, p, .. } = t else {
            unreachable!("a property place the plan keeps")
        };
        let mut hazards: Vec<&E> = vec![&**p];
        hazards.extend(after.iter().copied());
        let b = self.operand(o, &hazards);
        match literal_key(p) {
            Some(name) => {
                let k = self.key(name);
                (b, Member::Name(k))
            }
            None => {
                let key = self.operand(p, after);
                (b, Member::Index(key))
            }
        }
    }

    fn read_member(&mut self, dst: Reg, b: Reg, m: &Member) {
        self.ins.push(match *m {
            Member::Name(k) => I::Get(dst, b, k),
            Member::Index(key) => I::GetIdx(dst, b, key),
        });
    }

    fn write_member(&mut self, b: Reg, m: &Member, v: Reg) {
        self.ins.push(match *m {
            Member::Name(k) => I::Set(b, k, v),
            Member::Index(key) => I::SetIdx(b, key, v),
        });
    }

    fn assign(&mut self, op: &Op, t: &E, v: &E, dst: Reg) {
        if matches!(t, E::Get { .. }) {
            return self.assign_member(op, t, v, dst);
        }
        if let E::Pattern { pat } = t {
            let tv = self.tmp();
            self.expr(v, tv);
            let mut names = Vec::new();
            pat_ids(pat, &mut names);
            if let Some((n, _)) = names.iter().find(|(_, r)| !self.declared(*r)) {
                let k = self.name(n);
                self.ins.push(I::Tdz(k));
                return;
            }
            self.ins.push(I::Move(dst, tv));
            let k = self.k(K::Pat(keep(&**pat)));
            self.ins.push(I::BindRegs(k, tv));
            return;
        }
        // `x = v` into a name's register: the value goes straight there.
        if op.code == OpCode::Assign {
            if let Some(reg) = reg_of(t) {
                if self.declared(reg) {
                    self.write_local(v, reg as Reg);
                    if reg as Reg != dst {
                        self.ins.push(I::Move(dst, reg as Reg));
                    }
                    return;
                }
            }
            // The value first, then the place: as the compiled closures do it.
            let tv = self.tmp();
            self.expr(v, tv);
            self.store(t, tv);
            self.ins.push(I::Move(dst, tv));
            return;
        }
        if matches!(&**op, "&&=" | "||=" | "??=") {
            let c = self.tmp();
            self.expr(t, c);
            let end = self.label();
            self.ins.push(I::Move(dst, c));
            self.ins.push(match &**op {
                "&&=" => I::JmpF(c, end as u32),
                "||=" => I::JmpT(c, end as u32),
                _ => I::JmpNotNullish(c, end as u32),
            });
            let tv = self.tmp();
            self.expr(v, tv);
            self.store(t, tv);
            self.ins.push(I::Move(dst, tv));
            self.place(end);
            return;
        }
        // `t op= v`: the current value, then the right side, then the write.
        let text = &op[..op.len() - 1];
        let k = self.k(K::BinOp(op.bin, keep(text)));
        if let Some(reg) = reg_of(t).filter(|&r| self.declared(r)) {
            let cur = if writes(v, reg) {
                let c = self.tmp();
                self.ins.push(I::Move(c, reg as Reg));
                c
            } else {
                reg as Reg
            };
            let rv = self.operand(v, &[]);
            self.ins.push(I::Bin(reg as Reg, cur, rv, k));
            if reg as Reg != dst {
                self.ins.push(I::Move(dst, reg as Reg));
            }
            return;
        }
        let c = self.tmp();
        self.expr(t, c);
        let rv = self.operand(v, &[]);
        self.ins.push(I::Bin(c, c, rv, k));
        self.store(t, c);
        self.ins.push(I::Move(dst, c));
    }
}
