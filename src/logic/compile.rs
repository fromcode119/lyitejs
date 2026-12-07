//! A function body made ready to run: each statement and expression becomes a small closure that does exactly its
//! own work, worked out once, the first time the function is called. The tree walk in `interp` decides at every
//! step what kind of node it is looking at, through one large function; here that is decided once.
//!
//! Only the forms a render runs most are made here. Every other form becomes a closure that hands its node to the
//! tree walk, so the two always agree on what a program means.

use std::rc::Rc;

use super::interp::{num_binary, written, Callee, Ctl, Cx, Interp, R};
use super::ir::{Func, Lay, Lit, OpCode, Pat, E, S};
use super::value::{Closure, Kind, Resolved, Scope, Slot, O, V};

pub type Ex = Box<dyn Fn(&Interp<'_>, &Cx) -> R<V>>;
type St = Box<dyn Fn(&Interp<'_>, &Cx) -> R<()>>;

/// A body: the function declarations it hoists, then its statements.
pub struct Body {
    hoisted: Box<[(Rc<str>, Rc<Func>)]>,
    statements: Box<[St]>,
    /// A last statement `return v`: its value, which a call takes as it is instead of through `Ctl::Ret`.
    tail: Option<Ex>,
    /// For a function whose parameters are all plain names of its own scope (no default, no rest, no
    /// `arguments`, not async or a generator): the slot of each, so a call writes its arguments straight in.
    params: Option<Box<[u32]>>,
    /// The scope of a call that returned with nothing keeping it, kept for the next call (see `Scope::recycle`).
    spare: std::cell::Cell<Option<Rc<Scope>>>,
}

/// The program's nodes outlive the closures made from them: a closure is kept in the `Func` whose body holds the
/// node, and goes with it.
fn keep<T: ?Sized>(x: &T) -> &'static T {
    // SAFETY: see above; the node is never moved or dropped while the `Func` that owns it is alive.
    unsafe { &*(x as *const T) }
}

impl Body {
    pub fn of(body: &[S]) -> Body {
        let hoisted = body
            .iter()
            .filter_map(|s| match s {
                S::Let {
                    pat: Pat::Id { n, .. },
                    v: E::Fn { func },
                } if !func.arrow => Some((n.clone(), func.clone())),
                _ => None,
            })
            .collect();
        let (statements, tail) = match body.split_last() {
            Some((S::Ret { v }, rest)) => (rest, Some(expr(v))),
            _ => (body, None),
        };
        Body {
            hoisted,
            statements: statements.iter().map(statement).collect(),
            tail,
            params: None,
            spare: std::cell::Cell::new(None),
        }
    }

    /// The body of `func`, made the first time it is called.
    #[inline]
    pub fn of_func(func: &Func) -> &Body {
        func.compiled.get_or_init(|| Body {
            params: plain_params(func),
            ..Body::of(&func.body)
        })
    }

    /// The scope a call of `func` runs in: the spare one when there is one.
    #[inline]
    pub fn scope(&self, it: &Interp<'_>, func: &Func, env: &Rc<Scope>) -> Rc<Scope> {
        match self.spare.take() {
            Some(s) => Scope::reuse(s, env),
            None => it.fn_scope(func, env),
        }
    }

    /// Takes back the scope of a call or block that has finished, if nothing else holds it. Only a scope made
    /// for this body is given back: never the closure's own, which a function declaring no names runs in.
    #[inline]
    fn release(&self, scope: Rc<Scope>) {
        if let Some(s) = Scope::recycle(scope) {
            self.spare.set(Some(s));
        }
    }

    /// Takes back the scope a call of `func` ran in.
    #[inline]
    pub fn release_call(&self, scope: Rc<Scope>, func: &Func) {
        if func.layout.get().is_some_and(|l| !l.names.is_empty()) {
            self.release(scope);
        }
    }

    /// The slot of each parameter, when they are all plain names of the function's own scope.
    #[inline]
    pub fn plain_params(&self) -> Option<&[u32]> {
        self.params.as_deref()
    }

    #[inline]
    fn hoist(&self, it: &Interp<'_>, cx: &Cx) {
        for (n, func) in self.hoisted.iter() {
            cx.scope.declare(n, it.closure(func, cx));
        }
    }

    /// Runs the body as a block: a `return` leaves through `Ctl::Ret`, to the call that is returning.
    #[inline]
    pub fn run(&self, it: &Interp<'_>, cx: &Cx) -> R<()> {
        self.hoist(it, cx);
        for s in self.statements.iter() {
            s(it, cx)?;
        }
        match &self.tail {
            Some(t) => Err(Ctl::Ret(t(it, cx)?)),
            None => Ok(()),
        }
    }

    /// Runs the body of a function being called, to the value it returns.
    #[inline]
    pub fn call(&self, it: &Interp<'_>, cx: &Cx) -> R<V> {
        self.hoist(it, cx);
        for s in self.statements.iter() {
            match s(it, cx) {
                Ok(()) => {}
                Err(Ctl::Ret(v)) => return Ok(v),
                Err(e) => return Err(e),
            }
        }
        match &self.tail {
            Some(t) => t(it, cx),
            None => Ok(V::Undef),
        }
    }
}

fn plain_params(func: &Func) -> Option<Box<[u32]>> {
    if func.args || func.gen || func.is_async {
        return None;
    }
    let layout = func.layout.get()?;
    func.params
        .iter()
        .map(|p| match (&p.pat, &p.def, p.rest) {
            (Pat::Id { r, .. }, None, false) => r
                .get()
                .filter(|r| r.hops == 0 && Rc::ptr_eq(&r.layout, layout))
                .map(|r| r.slot),
            _ => None,
        })
        .collect()
}

/// A call from compiled code. A closure whose parameters are plain names gets each argument written straight
/// into its slot, without a list of them and without the general call; anything else goes through `Interp::call`.
#[inline]
fn call(it: &Interp<'_>, cx: &Cx, f: &V, this: V, list: &[Opd]) -> R<V> {
    let clo: Option<Rc<Closure>> = match f {
        V::Obj(o) => match &o.0.borrow().kind {
            Kind::Func(c) => Some(c.clone()),
            _ => None,
        },
        _ => None,
    };
    if let Some(clo) = clo {
        let body = Body::of_func(&clo.func);
        if let Some(slots) = &body.params {
            let scope = body.scope(it, &clo.func, &clo.env);
            if slots.is_empty() {
                // No parameters: the arguments are still evaluated, for what they do. The scope may be the
                // closure's own, which they can read, so it is not borrowed here.
                for a in list.iter() {
                    a.get(it, cx)?;
                }
            } else {
                // A function with parameters has names, so the scope is new or a spare one: nothing else can
                // reach it while the arguments are evaluated.
                let mut s = scope.slots.borrow_mut();
                for (i, a) in list.iter().enumerate() {
                    let v = a.get(it, cx)?;
                    if let Some(&k) = slots.get(i) {
                        s[k as usize] = Some(v);
                    }
                }
                for &k in slots.iter().skip(list.len()) {
                    s[k as usize] = Some(V::Undef);
                }
            }
            return it.run_body(&clo, body, this, scope);
        }
    }
    let args = run_args(list, it, cx)?;
    it.call(f, this, args)
}

/// A block: its own scope when it declares names, then its body.
struct Block {
    lay: &'static Lay,
    body: Body,
}

impl Block {
    fn of(body: &[S], lay: &Lay) -> Block {
        Block {
            lay: keep(lay),
            body: Body::of(body),
        }
    }

    #[inline]
    fn run(&self, it: &Interp<'_>, cx: &Cx) -> R<()> {
        match self.lay.get() {
            Some(l) if l.names.is_empty() => self.body.run(it, cx),
            Some(l) => {
                let scope = match self.body.spare.take() {
                    Some(s) => Scope::reuse(s, &cx.scope),
                    None => Scope::with_layout(&cx.scope, l),
                };
                let inner = Cx {
                    scope,
                    this: cx.this.clone(),
                    home: cx.home.clone(),
                    class: cx.class.clone(),
                };
                let result = self.body.run(it, &inner);
                self.body.release(inner.scope);
                result
            }
            None => {
                let inner = it.scoped(cx, self.lay);
                self.body.run(it, inner.as_ref().unwrap_or(cx))
            }
        }
    }
}

fn fallback_statement(s: &S) -> St {
    let s = keep(s);
    Box::new(move |it, cx| it.exec(s, cx))
}

fn statement(s: &S) -> St {
    match s {
        S::Let {
            pat: Pat::Id { .. },
            v: E::Fn { func },
        } if !func.arrow => Box::new(|_, _| Ok(())),
        S::Let { pat, v } => {
            let value = expr(v);
            let pat = keep(pat);
            if let Pat::Id { r, .. } = pat {
                return Box::new(move |it, cx| {
                    let v = value(it, cx)?;
                    match r.get() {
                        Some(r) if r.hops == 0 && Rc::ptr_eq(&cx.scope.layout, &r.layout) => {
                            cx.scope.slots.borrow_mut()[r.slot as usize] = Some(v);
                            Ok(())
                        }
                        _ => it.bind(pat, v, cx, true),
                    }
                });
            }
            Box::new(move |it, cx| {
                let v = value(it, cx)?;
                it.bind(pat, v, cx, true)
            })
        }
        S::Ret { v } => {
            let v = expr(v);
            Box::new(move |it, cx| Err(Ctl::Ret(v(it, cx)?)))
        }
        S::Expr { v } => {
            let v = expr(v);
            Box::new(move |it, cx| v(it, cx).map(|_| ()))
        }
        S::If { c, t, e, lt, le } => {
            let c = expr(c);
            let t = Block::of(t, lt);
            let e = Block::of(e, le);
            Box::new(move |it, cx| {
                if c(it, cx)?.truthy() {
                    t.run(it, cx)
                } else {
                    e.run(it, cx)
                }
            })
        }
        S::Block { body, l } => {
            let b = Block::of(body, l);
            Box::new(move |it, cx| b.run(it, cx))
        }
        S::For {
            init,
            c,
            step,
            body,
            lo,
            lb,
        } => {
            let init: Box<[St]> = init.iter().map(statement).collect();
            let c = expr(c);
            let step = expr(step);
            let body = Block::of(body, lb);
            let lo = keep(lo);
            Box::new(move |it, cx| {
                let outer = it.scoped(cx, lo);
                let outer = outer.as_ref().unwrap_or(cx);
                for s in init.iter() {
                    s(it, outer)?;
                }
                let mut guard = 0u64;
                while c(it, outer)?.truthy() {
                    guard += 1;
                    if guard > 50_000_000 {
                        return it.unsupported("a loop ran more than 50 million times");
                    }
                    match body.run(it, outer) {
                        Err(Ctl::Brk(None)) => break,
                        Err(Ctl::Cont(None)) => {}
                        other => other?,
                    }
                    step(it, outer)?;
                }
                Ok(())
            })
        }
        _ => fallback_statement(s),
    }
}

fn fallback(e: &E) -> Ex {
    let e = keep(e);
    Box::new(move |it, cx| it.eval(e, cx))
}

/// An operand: a variable or a constant is read in place, anything else through its closure.
enum Opd {
    Var(&'static E, &'static Rc<str>, &'static Resolved),
    Lit(V),
    This,
    Ex(Ex),
}

impl Opd {
    fn of(e: &E) -> Opd {
        let e = keep(e);
        match e {
            E::Var { n, r } => match r.get() {
                Some(r) => Opd::Var(e, n, r),
                None => Opd::Ex(fallback(e)),
            },
            E::Lit(Lit::Prim(v)) => Opd::Lit(v.clone()),
            E::This => Opd::This,
            _ => Opd::Ex(expr(e)),
        }
    }

    #[inline(always)]
    fn get(&self, it: &Interp<'_>, cx: &Cx) -> R<V> {
        match self {
            Opd::Var(e, n, r) => match cx.scope.get_resolved(r, n) {
                Some(v) => Ok(v),
                None => it.eval_full(e, cx),
            },
            Opd::Lit(v) => Ok(v.clone()),
            Opd::This => Ok(cx.this.clone()),
            Opd::Ex(f) => f(it, cx),
        }
    }
}

/// A variable the loader resolved, read from its slot.
fn var(e: &'static E, n: &'static Rc<str>, r: &'static Resolved) -> Ex {
    Box::new(move |it, cx| match cx.scope.get_resolved(r, n) {
        Some(v) => Ok(v),
        None => it.eval_full(e, cx),
    })
}

fn set_var(it: &Interp<'_>, t: &E, scope: &Scope, n: &Rc<str>, r: &Resolved, v: V, cx: &Cx) -> R<()> {
    if scope.set_resolved(r, n, v.clone()) {
        Ok(())
    } else {
        it.assign_to(t, v, cx)
    }
}

fn args(list: &[E]) -> Option<Box<[Opd]>> {
    if list.iter().any(|a| matches!(a, E::Spread { .. })) {
        return None;
    }
    Some(list.iter().map(Opd::of).collect())
}

#[inline]
fn run_args(list: &[Opd], it: &Interp<'_>, cx: &Cx) -> R<Vec<V>> {
    let mut out = Vec::with_capacity(list.len());
    for a in list {
        out.push(a.get(it, cx)?);
    }
    Ok(out)
}

/// A property name written in the code: `o.name`, `o["name"]`.
fn literal_key(p: &E) -> Option<Rc<str>> {
    match p {
        E::Lit(Lit::Prim(V::Str(s))) => Some(s.clone()),
        _ => None,
    }
}

pub fn expr(e: &E) -> Ex {
    let e = keep(e);
    match e {
        E::Var { n, r } => match r.get() {
            Some(r) => var(e, n, r),
            None => fallback(e),
        },
        E::Lit(Lit::Prim(v)) => {
            let v = v.clone();
            Box::new(move |_, _| Ok(v.clone()))
        }
        E::This => Box::new(|_, cx| Ok(cx.this.clone())),
        E::Undef => Box::new(|_, _| Ok(V::Undef)),
        E::Bin { op, a, b } => {
            let (a, b) = (Opd::of(a), Opd::of(b));
            let code = op.code;
            Box::new(move |it, cx| {
                let l = a.get(it, cx)?;
                let r = b.get(it, cx)?;
                if let (V::Num(x), V::Num(y)) = (&l, &r) {
                    if let Some(v) = num_binary(code, *x, *y) {
                        return Ok(v);
                    }
                }
                it.binary(op, l, r)
            })
        }
        E::Logic { op, a, b } => {
            let (a, b) = (Opd::of(a), Opd::of(b));
            let code = op.code;
            Box::new(move |it, cx| {
                let left = a.get(it, cx)?;
                let use_left = match code {
                    OpCode::And => !left.truthy(),
                    OpCode::Or => left.truthy(),
                    _ => !left.is_nullish(),
                };
                if use_left {
                    Ok(left)
                } else {
                    b.get(it, cx)
                }
            })
        }
        E::Cond { c, t, e } => {
            let (c, t, e) = (Opd::of(c), Opd::of(t), Opd::of(e));
            Box::new(move |it, cx| {
                if c.get(it, cx)?.truthy() {
                    t.get(it, cx)
                } else {
                    e.get(it, cx)
                }
            })
        }
        E::Un { op, a } if op.code == OpCode::Not => {
            let a = expr(a);
            Box::new(move |it, cx| Ok(V::Bool(!a(it, cx)?.truthy())))
        }
        E::Update { op, prefix, t } => {
            let (E::Var { n, r }, Some(_)) = (&**t, t_resolved(t)) else {
                return fallback(e);
            };
            let inc = op.code == OpCode::Inc;
            let prefix = *prefix;
            Box::new(move |it, cx| {
                let r = r.get().unwrap();
                if let Some(V::Num(old)) = cx.scope.get_resolved(r, n) {
                    let new = if inc { old + 1.0 } else { old - 1.0 };
                    if cx.scope.set_resolved(r, n, V::Num(new)) {
                        return Ok(V::Num(if prefix { new } else { old }));
                    }
                }
                it.eval_full(e, cx)
            })
        }
        E::Assign { op, t, v } if !matches!(&**op, "&&=" | "||=" | "??=") => {
            let value = expr(v);
            let resolved = match &**t {
                E::Var { n, r } => r.get().map(|r| (n, r)),
                _ => None,
            };
            if op.code == OpCode::Assign {
                return match resolved {
                    Some((n, r)) => Box::new(move |it, cx| {
                        let v = value(it, cx)?;
                        set_var(it, t, &cx.scope, n, r, v.clone(), cx)?;
                        Ok(v)
                    }),
                    None => Box::new(move |it, cx| {
                        let v = value(it, cx)?;
                        it.assign_to(t, v.clone(), cx)?;
                        Ok(v)
                    }),
                };
            }
            let cur = Opd::of(t);
            let value = Opd::of(v);
            let bin = op.bin;
            Box::new(move |it, cx| {
                let c = cur.get(it, cx)?;
                let rhs = value.get(it, cx)?;
                let v = match (&c, &rhs) {
                    (V::Num(x), V::Num(y)) if num_binary(bin, *x, *y).is_some() => num_binary(bin, *x, *y).unwrap(),
                    _ => it.binary(&op[..op.len() - 1], c, rhs)?,
                };
                match resolved {
                    Some((n, r)) => set_var(it, t, &cx.scope, n, r, v.clone(), cx)?,
                    None => it.assign_to(t, v.clone(), cx)?,
                }
                Ok(v)
            })
        }
        E::Get {
            o,
            p,
            opt: false,
            chain: false,
        } if !matches!(**o, E::Super) => {
            let base = Opd::of(o);
            match literal_key(p) {
                Some(k) => {
                    let key = V::Str(k.clone());
                    Box::new(move |it, cx| {
                        let b = base.get(it, cx)?;
                        if let V::Obj(ob) = &b {
                            if let Some(v) = ob.plain_get(&k) {
                                return Ok(v);
                            }
                        }
                        it.get(&b, &key)
                    })
                }
                None => {
                    let key = Opd::of(p);
                    Box::new(move |it, cx| {
                        let b = base.get(it, cx)?;
                        let k = key.get(it, cx)?;
                        if let (V::Obj(ob), V::Str(k)) = (&b, &k) {
                            if let Some(v) = ob.plain_get(k) {
                                return Ok(v);
                            }
                        }
                        it.get(&b, &k)
                    })
                }
            }
        }
        E::Call {
            f,
            a,
            opt: false,
            chain: false,
        } => {
            let Some(list) = args(a) else { return fallback(e) };
            match &**f {
                E::Get {
                    o,
                    p,
                    opt: false,
                    chain: false,
                } if !matches!(**o, E::Super) => {
                    let Some(key) = literal_key(p) else { return fallback(e) };
                    let base = Opd::of(o);
                    Box::new(move |it, cx| {
                        let b = base.get(it, cx)?;
                        let func = match it.method(&b, &key)? {
                            Callee::Value(v) => v,
                            Callee::Native(n) => {
                                let args = run_args(&list, it, cx)?;
                                return it.call_native(n, b, args);
                            }
                        };
                        if !matches!(func, V::Obj(_)) {
                            return it.type_error(format!(
                                "{}.{key} is not a function",
                                written(o).unwrap_or_else(|| it.describe(&b))
                            ));
                        }
                        call(it, cx, &func, b, &list)
                    })
                }
                E::Get { .. } | E::Call { .. } | E::Super => fallback(e),
                _ => {
                    let func = expr(f);
                    Box::new(move |it, cx| {
                        let fv = func(it, cx)?;
                        if !matches!(fv, V::Obj(_)) {
                            let what = written(f).unwrap_or_else(|| it.describe(&fv));
                            return it.type_error(format!("{what} is not a function"));
                        }
                        call(it, cx, &fv, V::Undef, &list)
                    })
                }
            }
        }
        E::Arr { items } if !items.iter().any(|i| matches!(i, E::Spread { .. })) => {
            let items: Box<[Opd]> = items.iter().map(Opd::of).collect();
            Box::new(move |it, cx| Ok(V::Obj(O::new(Kind::Array(run_args(&items, it, cx)?), None))))
        }
        E::Obj { props } => {
            // Distinct keys written in the code, each with a plain value: made in one pass, without looking for
            // a key the object cannot have yet.
            let mut keys: Vec<Rc<str>> = Vec::with_capacity(props.len());
            let mut values: Vec<Ex> = Vec::with_capacity(props.len());
            for p in props.iter() {
                let E::Prop { key, v } = p else { return fallback(e) };
                let Some(k) = literal_key(key) else { return fallback(e) };
                if keys.contains(&k) {
                    return fallback(e);
                }
                keys.push(k);
                values.push(expr(v));
            }
            Box::new(move |it, cx| {
                let o = O::new(Kind::Plain, None);
                {
                    let mut d = o.0.borrow_mut();
                    d.props.reserve(keys.len());
                }
                for (k, v) in keys.iter().zip(values.iter()) {
                    let value = v(it, cx)?;
                    o.0.borrow_mut().props.push_new(k.clone(), Slot::Data(value));
                }
                Ok(V::Obj(o))
            })
        }
        _ => fallback(e),
    }
}

fn t_resolved(t: &E) -> Option<()> {
    match t {
        E::Var { r, .. } => r.get().map(|_| ()),
        _ => None,
    }
}
