//! A function body made ready to run: each statement and expression becomes a small closure that does exactly its
//! own work, worked out once, the first time the function is called. The tree walk in `interp` decides at every
//! step what kind of node it is looking at, through one large function; here that is decided once.
//!
//! Each form does what the tree walk does for it, through the same helpers. A form not made here (a class, a JSX
//! element, `import()`) becomes a closure that hands its node to the tree walk, so the two always agree.

use super::sealed::Shared;
use crate::logic::jstr::Str;
use std::cell::OnceCell;
use std::rc::Rc;

use super::builtins::Group;
use super::interp::{num_binary, to_i32, to_u32, type_name, Callee, Ctl, Cx, Interp, R};
use super::ir::{Func, Lay, Lit, Op, OpCode, Pat, TplPart, E, S};
use super::props::Props;
use super::regexp::Re;
use super::value::{num_to_str, strict_eq, Closure, Kind, PropCache, Resolved, Scope, Slot, O, V};

pub type Ex = Box<dyn Fn(&Interp<'_>, &Cx) -> R<V>>;
pub(crate) type St = Box<dyn Fn(&Interp<'_>, &Cx) -> R<()>>;

/// Where a call writes its arguments: the slot of each named parameter, the slot of a rest parameter, and the
/// defaults, run in the function's own scope for a parameter that got `undefined`, each with the place of its
/// parameter in `slots`.
pub struct Params {
    pub slots: Box<[u32]>,
    pub rest: Option<u32>,
    defaults: Box<[(usize, Ex)]>,
    /// Whether a default may read its own parameter or a later one, which must then be uninitialised (its
    /// temporal dead zone). Without one, each default is simply filled in.
    tdz: bool,
}

impl Params {
    /// Whether a call writes anything into the scope: a function without parameters may run in its closure's own.
    #[inline]
    pub fn is_empty(&self) -> bool {
        self.slots.is_empty() && self.rest.is_none()
    }

    /// Writes the arguments a call was given, in order, into the slots of a scope made for it.
    #[inline]
    pub fn write(&self, s: &mut [Option<V>], mut args: impl Iterator<Item = V>) {
        for &k in self.slots.iter() {
            s[k as usize] = Some(args.next().unwrap_or(V::Undef));
        }
        if let Some(k) = self.rest {
            s[k as usize] = Some(V::Obj(O::new(Kind::Array(args.collect()), None)));
        }
    }

    /// Runs the default of each parameter that is `undefined`, in order, in the scope of the call. From the first
    /// parameter with a default on, each one is bound in its turn and is uninitialised until then, so a default
    /// that reads its own parameter or a later one throws a ReferenceError, as in JavaScript.
    #[inline]
    pub fn fill_defaults(&self, it: &Interp<'_>, cx: &Cx) -> R<()> {
        let Some(&(first, _)) = self.defaults.first() else {
            return Ok(());
        };
        if !self.tdz {
            for (i, def) in self.defaults.iter() {
                let k = self.slots[*i] as usize;
                let missing = matches!(cx.scope.slots.borrow()[k], Some(V::Undef) | None);
                if missing {
                    let v = def(it, cx)?;
                    cx.scope.slots.borrow_mut()[k] = Some(v);
                }
            }
            return Ok(());
        }
        let mut later: smallvec::SmallVec<[Option<V>; 4]> = {
            let mut s = cx.scope.slots.borrow_mut();
            self.slots[first..]
                .iter()
                .chain(self.rest.iter())
                .map(|&k| s[k as usize].take())
                .collect()
        };
        let mut defaults = self.defaults.iter().peekable();
        for (j, &k) in self.slots[first..].iter().enumerate() {
            let mut v = later[j].take();
            if let Some((_, def)) = defaults.next_if(|(i, _)| *i == first + j) {
                if matches!(v, Some(V::Undef) | None) {
                    v = Some(def(it, cx)?);
                }
            }
            cx.scope.slots.borrow_mut()[k as usize] = v;
        }
        if let Some(k) = self.rest {
            cx.scope.slots.borrow_mut()[k as usize] = later.last_mut().and_then(Option::take);
        }
        Ok(())
    }
}

/// A body: the function declarations it hoists, then its statements.
pub struct Body {
    hoisted: Box<[(Str, Shared<Func>)]>,
    statements: Box<[St]>,
    /// A last statement `return v`: its value, which a call takes as it is instead of through `Ctl::Ret`.
    tail: Option<Ex>,
    /// For a function whose parameters are all plain names of its own scope (not async or a generator, and not
    /// reading `arguments`): where each goes, so a call writes its arguments straight in.
    params: Option<Params>,
    /// The scope of a call that returned with nothing keeping it, kept for the next call (see `Scope::recycle`).
    spare: std::cell::Cell<Option<Shared<Scope>>>,
}

/// The program's nodes outlive the closures made from them: a closure is kept in the `Func` whose body holds the
/// node, and goes with it.
pub(crate) fn keep<T: ?Sized>(x: &T) -> &'static T {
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
        func.read().compiled.get_or_init(|| {
            let _code = crate::alloc::for_code();
            debug_assert!(func.plan().is_none(), "a function the register machine runs");
            // In a generator's body, an expression that may stop it keeps its operands (see `held`).
            let outer = GENERATOR.with(|g| g.replace(func.gen));
            let body = Body {
                params: plain_params(func),
                ..Body::of(func.body())
            };
            GENERATOR.with(|g| g.set(outer));
            Box::new(body)
        })
    }

    /// The scope a call of `func` runs in: the spare one when there is one.
    #[inline]
    pub fn scope(&self, it: &Interp<'_>, func: &Func, env: &Shared<Scope>) -> Shared<Scope> {
        match crate::logic::spare_take(&self.spare) {
            Some(s) => Scope::reuse(s, env),
            None => it.fn_scope(func, env),
        }
    }

    /// Takes back the scope of a call or block that has finished, if nothing else holds it. Only a scope made
    /// for this body is given back: never the closure's own, which a function declaring no names runs in.
    #[inline]
    fn release(&self, scope: Shared<Scope>) {
        if let Some(s) = Scope::recycle(scope) {
            crate::logic::spare_put(&self.spare, s);
        }
    }

    /// Takes back the scope a call of `func` ran in.
    #[inline]
    pub fn release_call(&self, scope: Shared<Scope>, func: &Func) {
        if func.layout().get().is_some_and(|l| !l.names.is_empty()) {
            self.release(scope);
        }
    }

    /// Where a call writes its arguments, when the parameters are all plain names of the function's own scope.
    #[inline]
    pub fn plain_params(&self) -> Option<&Params> {
        self.params.as_ref()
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

fn plain_params(func: &Func) -> Option<Params> {
    if func.args || func.gen || func.is_async {
        return None;
    }
    let layout = func.layout().get()?;
    let mut slots = Vec::with_capacity(func.params().len());
    let mut rest = None;
    let mut defaults = Vec::new();
    let names: Vec<&str> = func
        .params()
        .iter()
        .map(|p| match &p.pat {
            Pat::Id { n, .. } => &**n,
            _ => "",
        })
        .collect();
    let mut tdz = false;
    for (i, p) in func.params().iter().enumerate() {
        let Pat::Id { r, .. } = &p.pat else { return None };
        let slot = r
            .get()
            .filter(|r| r.hops == 0 && crate::logic::sealed::Shared::ptr_eq(&r.layout, layout))?
            .slot;
        if p.rest {
            // Only the last parameter can be a rest one, and it has no default.
            if i + 1 != func.params().len() || p.def.is_some() {
                return None;
            }
            rest = Some(slot);
            continue;
        }
        if let Some(def) = &p.def {
            tdz |= may_read(def, &names[i..]);
            defaults.push((slots.len(), expr(def)));
        }
        slots.push(slot);
    }
    Some(Params {
        slots: slots.into(),
        rest,
        defaults: defaults.into(),
        tdz,
    })
}

/// Whether `e` may read one of `names` while it is evaluated. Conservative: a function, a class or anything not
/// listed here may.
fn may_read(e: &E, names: &[&str]) -> bool {
    let any = |items: &[E]| items.iter().any(|x| may_read(x, names));
    match e {
        E::Lit(_) | E::Undef | E::This | E::Global { .. } | E::Host { .. } | E::React { .. } | E::Ref { .. } => false,
        E::Var { n, .. } => names.contains(&&**n),
        E::Get { o, p, .. } => may_read(o, names) || may_read(p, names),
        E::Un { a, .. } => may_read(a, names),
        E::Spread { v } => may_read(v, names),
        E::Bin { a, b, .. } | E::Logic { a, b, .. } => may_read(a, names) || may_read(b, names),
        E::Cond { c, t, e } => may_read(c, names) || may_read(t, names) || may_read(e, names),
        E::Chain { items, .. } | E::Seq { items } | E::Arr { items } => any(items),
        E::Obj { props } => any(props),
        E::Prop { key, v } => may_read(key, names) || may_read(v, names),
        E::Call { f, a, .. } | E::New { f, a } => may_read(f, names) || any(a),
        _ => true,
    }
}

/// What a call from compiled code calls, read from the function object before anything runs.
enum Target {
    Closure(Shared<Closure>),
    Native(&'static str, Option<V>),
    Other,
}

/// A call from compiled code. A closure whose parameters are plain names gets each argument written straight
/// into its slot, without a list of them and without the general call; anything else goes through `Interp::call`.
#[inline]
fn call(it: &Interp<'_>, cx: &Cx, f: &V, this: V, list: &[Opd]) -> R<V> {
    let target = match f {
        V::Obj(o) => match &o.0.borrow().kind {
            Kind::Func(c) => Target::Closure(c.clone()),
            Kind::Native(n, bound) => Target::Native(n, bound.clone()),
            _ => Target::Other,
        },
        _ => Target::Other,
    };
    let clo = match target {
        Target::Closure(c) => Some(c),
        // A built-in reads its arguments in place: no list is made for them.
        Target::Native(n, bound) => {
            let args = run_args_small(list, it, cx)?;
            return it.call_native(n, bound.unwrap_or(this), &args);
        }
        Target::Other => None,
    };
    if let Some(clo) = clo {
        if super::vm::runs(&clo.func) {
            let mut args = run_args_small(list, it, cx)?;
            return super::vm::invoke(it, &clo, this, &mut args);
        }
        let body = Body::of_func(&clo.func);
        if let Some(params) = &body.params {
            let scope = body.scope(it, &clo.func, &clo.env);
            if params.is_empty() {
                // No parameters: the arguments are still evaluated, for what they do. The scope may be the
                // closure's own, which they can read, so it is not borrowed here.
                for a in list.iter() {
                    a.get(it, cx)?;
                }
            } else {
                // A function with parameters has names, so the scope is new or a spare one: nothing else can
                // reach it while the arguments are evaluated.
                let mut s = scope.slots.borrow_mut();
                let slots = &params.slots;
                let mut rest = Vec::new();
                for (i, a) in list.iter().enumerate() {
                    let v = a.get(it, cx)?;
                    match slots.get(i) {
                        Some(&k) => s[k as usize] = Some(v),
                        None if params.rest.is_some() => rest.push(v),
                        None => {}
                    }
                }
                for &k in slots.iter().skip(list.len()) {
                    s[k as usize] = Some(V::Undef);
                }
                if let Some(k) = params.rest {
                    s[k as usize] = Some(V::Obj(O::new(Kind::Array(rest), None)));
                }
            }
            return it.run_body(&clo, body, this, scope);
        }
    }
    let args = run_args(list, it, cx)?;
    it.call(f, this, args)
}

/// The scope of one pass of a `for…of` or `for…in` loop, new for each pass as JavaScript makes it. A pass that
/// left nothing holding its scope gives it back, emptied, to the next pass instead of a new one being made.
struct Pass {
    lay: &'static Lay,
    spare: std::cell::Cell<Option<Shared<Scope>>>,
}

impl Pass {
    fn of(lay: &Lay) -> Pass {
        Pass {
            lay: keep(lay),
            spare: std::cell::Cell::new(None),
        }
    }

    #[inline]
    fn enter(&self, it: &Interp<'_>, cx: &Cx) -> Option<Cx> {
        match self.lay.get() {
            Some(l) if l.names.is_empty() => None,
            Some(l) => Some(Cx {
                scope: match crate::logic::spare_take(&self.spare) {
                    Some(s) => Scope::reuse(s, &cx.scope),
                    None => Scope::with_layout(&cx.scope, l),
                },
                ..cx.clone()
            }),
            None => it.scoped(cx, self.lay),
        }
    }

    #[inline]
    fn leave(&self, inner: Option<Cx>) {
        if let (Some(Cx { scope, .. }), Some(_)) = (inner, self.lay.get()) {
            if let Some(s) = Scope::recycle(scope) {
                crate::logic::spare_put(&self.spare, s);
            }
        }
    }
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
                let scope = match crate::logic::spare_take(&self.body.spare) {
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

pub(crate) fn statement(s: &S) -> St {
    statement_at(s, None)
}

/// A statement, for a loop the one a labelled `continue` names (`outer: for (…) { … continue outer; }`).
fn statement_at(s: &S, label: Option<&'static str>) -> St {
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
                        Some(r) if r.hops == 0 && crate::logic::sealed::Shared::ptr_eq(&cx.scope.layout, &r.layout) => {
                            cx.scope.slots.borrow_mut()[r.slot as usize] = Some(v);
                            Ok(())
                        }
                        _ => it.bind(pat, v, cx, true),
                    }
                });
            }
            let bind = pattern(pat, true);
            Box::new(move |it, cx| {
                let v = value(it, cx)?;
                bind(it, cx, v)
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
            let c = test(c);
            let t = Block::of(t, lt);
            let e = Block::of(e, le);
            Box::new(move |it, cx| if c(it, cx)? { t.run(it, cx) } else { e.run(it, cx) })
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
            let c = test(c);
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
                while c(it, outer)? {
                    guard += 1;
                    if guard > 50_000_000 {
                        return it.unsupported("a loop ran more than 50 million times");
                    }
                    match body.run(it, outer) {
                        Err(Ctl::Brk(None)) => break,
                        Err(Ctl::Cont(l)) if continues(&l, label) => {}
                        other => other?,
                    }
                    step(it, outer)?;
                }
                Ok(())
            })
        }
        S::While { c, body, l } => {
            let c = test(c);
            let body = Block::of(body, l);
            Box::new(move |it, cx| {
                while c(it, cx)? {
                    match body.run(it, cx) {
                        Err(Ctl::Brk(None)) => break,
                        Err(Ctl::Cont(l)) if continues(&l, label) => {}
                        other => other?,
                    }
                }
                Ok(())
            })
        }
        S::Do { c, body, l } => {
            let c = test(c);
            let body = Block::of(body, l);
            Box::new(move |it, cx| {
                loop {
                    match body.run(it, cx) {
                        Err(Ctl::Brk(None)) => break,
                        Err(Ctl::Cont(l)) if continues(&l, label) => {}
                        other => other?,
                    }
                    if !c(it, cx)? {
                        break;
                    }
                }
                Ok(())
            })
        }
        S::ForOf { pat, of, body, l, aw } => {
            let of = expr(of);
            let bind = pattern(pat, true);
            let body = Body::of(body);
            let pass = Pass::of(l);
            let aw = *aw;
            Box::new(move |it, cx| {
                let of = of(it, cx)?;
                it.for_of(&of, aw, label, &cx.scope, |item| {
                    let inner = pass.enter(it, cx);
                    let flow = bind(it, inner.as_ref().unwrap_or(cx), item)
                        .and_then(|()| body.run(it, inner.as_ref().unwrap_or(cx)));
                    pass.leave(inner);
                    flow
                })
            })
        }
        S::ForIn { pat, of, body, l } => {
            let of = expr(of);
            let bind = pattern(pat, true);
            let body = Body::of(body);
            let pass = Pass::of(l);
            Box::new(move |it, cx| {
                let target = of(it, cx)?;
                let _held = it.held.hold(&target);
                for k in it.for_in_keys(&target)? {
                    if !it.for_in_has(&target, &k) {
                        continue;
                    }
                    let inner = pass.enter(it, cx);
                    let flow = bind(it, inner.as_ref().unwrap_or(cx), V::Str(k))
                        .and_then(|()| body.run(it, inner.as_ref().unwrap_or(cx)));
                    pass.leave(inner);
                    match flow {
                        Err(Ctl::Brk(None)) => break,
                        Err(Ctl::Cont(l)) if continues(&l, label) => continue,
                        other => other?,
                    }
                }
                Ok(())
            })
        }
        S::Break { label } => {
            let label = keep(label);
            Box::new(move |_, _| Err(Ctl::Brk(label.clone())))
        }
        S::Continue { label } => {
            let label = keep(label);
            Box::new(move |_, _| Err(Ctl::Cont(label.clone())))
        }
        S::Throw { v } => {
            let v = expr(v);
            Box::new(move |it, cx| Err(Ctl::Throw(v(it, cx)?)))
        }
        S::Try {
            body,
            param,
            handler,
            fin,
            lb,
            lc,
            lf,
        } => {
            let body = Block::of(body, lb);
            let param = param.as_ref().map(|p| pattern(p, true));
            let handler = handler.as_deref().map(Body::of);
            let fin = fin.as_deref().map(|f| Block::of(f, lf));
            let lc = keep(lc);
            Box::new(move |it, cx| {
                let mut result = body.run(it, cx);
                if let (Err(Ctl::Throw(err)), Some(h)) = (&result, &handler) {
                    // Code the translation cannot run is never swallowed by the app's own `catch`.
                    if !it.is_unsupported(err) {
                        let err = err.clone();
                        let inner = it.scoped(cx, lc);
                        let inner = inner.as_ref().unwrap_or(cx);
                        if let Some(p) = &param {
                            p(it, inner, err)?;
                        }
                        result = h.run(it, inner);
                    }
                }
                if let (Some(f), false) = (&fin, matches!(result, Err(Ctl::Abandon))) {
                    // What the `try` ends with waits while the `finally` runs, which may stop a generator.
                    let _held = match &result {
                        Err(Ctl::Throw(v) | Ctl::Ret(v)) => Some(it.held.hold(v)),
                        _ => None,
                    };
                    f.run(it, cx)?;
                }
                result
            })
        }
        S::Switch { v, cases, l } => {
            let value = expr(v);
            let tests: Box<[Option<Ex>]> = cases.iter().map(|c| c.test.as_ref().map(expr)).collect();
            let bodies: Box<[Body]> = cases.iter().map(|c| Body::of(&c.body)).collect();
            let default = cases.iter().position(|c| c.test.is_none());
            let l = keep(l);
            Box::new(move |it, cx| {
                let value = value(it, cx)?;
                let _held = it.held.hold(&value);
                let inner = it.scoped(cx, l);
                let inner = inner.as_ref().unwrap_or(cx);
                let mut start = None;
                for (i, t) in tests.iter().enumerate() {
                    if let Some(t) = t {
                        if strict_eq(&t(it, inner)?, &value) {
                            start = Some(i);
                            break;
                        }
                    }
                }
                if let Some(start) = start.or(default) {
                    for b in &bodies[start..] {
                        match b.run(it, inner) {
                            Err(Ctl::Brk(None)) => return Ok(()),
                            other => other?,
                        }
                    }
                }
                Ok(())
            })
        }
        S::Label { label: name, body } => {
            let name = keep(name.as_str());
            if let [one] = &**body {
                if is_loop(one) {
                    let one = statement_at(one, Some(name));
                    return Box::new(move |it, cx| match one(it, cx) {
                        Err(Ctl::Brk(Some(l))) if l == name => Ok(()),
                        other => other,
                    });
                }
            }
            let body = Body::of(body);
            Box::new(move |it, cx| match body.run(it, cx) {
                Err(Ctl::Brk(Some(l))) if l == name => Ok(()),
                other => other,
            })
        }
    }
}

/// Whether a `continue` goes on with this loop: one without a label, or one naming the label the loop has.
#[inline]
pub(crate) fn continues(target: &Option<String>, label: Option<&str>) -> bool {
    match target {
        None => true,
        Some(t) => label == Some(t.as_str()),
    }
}

pub(crate) fn is_loop(s: &S) -> bool {
    matches!(
        s,
        S::For { .. } | S::While { .. } | S::Do { .. } | S::ForOf { .. } | S::ForIn { .. }
    )
}

/// Binds a value to a pattern, as `Interp::bind` does, with the pattern's defaults made ready to run.
pub(crate) type Bind = Box<dyn Fn(&Interp<'_>, &Cx, V) -> R<()>>;

/// A part of a pattern: its default, then how it binds.
type Item = (Option<Ex>, Bind);

/// A property of an object pattern: its name, or what computes it, and the part it binds.
type PatPart = (Str, Option<Ex>, Item);

pub(crate) fn pattern(p: &Pat, declare: bool) -> Bind {
    let p = keep(p);
    match p {
        Pat::Target { t } => Box::new(move |it, cx, v| it.assign_to(t, v, cx)),
        Pat::Id { n, r } if declare => Box::new(move |_, cx, v| {
            // The loader found the slot in this very scope: write it without searching the names.
            match r.get() {
                Some(r) if r.hops == 0 && crate::logic::sealed::Shared::ptr_eq(&cx.scope.layout, &r.layout) => {
                    cx.scope.slots.borrow_mut()[r.slot as usize] = Some(v);
                }
                _ => cx.scope.declare(n, v),
            }
            Ok(())
        }),
        Pat::Id { n, r } => Box::new(move |it, cx, v| {
            let done = match r.get() {
                Some(r) => cx.scope.set_resolved(r, n, v),
                None => cx.scope.assign(n, v),
            };
            if done {
                Ok(())
            } else {
                Err(it.name_error(&cx.scope, n))
            }
        }),
        Pat::Obj { props, rest, rp } => {
            let parts: Box<[PatPart]> = props
                .iter()
                .map(|p| {
                    let computed = p.computed.as_ref().map(expr);
                    (
                        p.key.clone(),
                        computed,
                        (p.def.as_ref().map(expr), pattern(&p.pat, declare)),
                    )
                })
                .collect();
            let computed_keys = props.iter().any(|p| p.computed.is_some());
            let rest = match (rest, rp) {
                (Some(r), _) => Some(rest_name(r, declare)),
                (None, Some(p)) => Some(pattern(p, declare)),
                (None, None) => None,
            };
            let named: Box<[Str]> = props.iter().map(|p| p.key.clone()).collect();
            Box::new(move |it, cx, v| {
                if v.is_nullish() {
                    return it.type_error("Cannot destructure undefined or null");
                }
                let _held = it.held.hold(&v);
                // The names taken so far, which a `...rest` leaves out: known up front unless some are computed.
                let mut taken: Vec<Str> = Vec::new();
                for (name, computed, (def, bind)) in parts.iter() {
                    let key = match computed {
                        Some(k) => {
                            let k = k(it, cx)?;
                            it.key(&k)?
                        }
                        None => name.clone(),
                    };
                    if computed_keys && rest.is_some() {
                        taken.push(key.clone());
                    }
                    let found = match &v {
                        V::Obj(o) => o.plain_get(&key),
                        _ => None,
                    };
                    let mut item = match found {
                        Some(x) => x,
                        None => it.get_str(&v, &key)?,
                    };
                    if matches!(item, V::Undef) {
                        if let Some(d) = def {
                            item = d(it, cx)?;
                        }
                    }
                    bind(it, cx, item)?;
                }
                if let Some(bind) = &rest {
                    let taken: &[Str] = if computed_keys { &taken } else { &named };
                    let out = O::new(Kind::Plain, None);
                    if let V::Obj(o) = &v {
                        for k in o.keys() {
                            if !taken.contains(&k) {
                                out.set_own(&k, it.get_str(&v, &k)?);
                            }
                        }
                    }
                    bind(it, cx, V::Obj(out))?;
                }
                Ok(())
            })
        }
        Pat::Arr { items, rest, rp } => {
            let pats: Box<[Option<&'static Pat>]> = items.iter().map(|i| i.as_ref().map(|i| keep(&i.pat))).collect();
            let rest_pat: Option<&'static Pat> = rp.as_deref().map(keep);
            let items: Box<[Option<Item>]> = items
                .iter()
                .map(|i| i.as_ref().map(|i| (i.def.as_ref().map(expr), pattern(&i.pat, declare))))
                .collect();
            let rest = match rp {
                Some(p) => Some(pattern(p, declare)),
                None => rest.as_ref().map(|r| rest_name(r, declare)),
            };
            Box::new(move |it, cx, v| {
                let bind_item = |item: &Option<Item>, mut x: V| -> R<()> {
                    if let Some((def, bind)) = item {
                        if matches!(x, V::Undef) {
                            if let Some(d) = def {
                                x = d(it, cx)?;
                            }
                        }
                        bind(it, cx, x)?;
                    }
                    Ok(())
                };
                // A short array, as `[key, value]` of `Object.entries`, is read in place.
                if rest.is_none() {
                    let direct = match &v {
                        V::Obj(o) => o.0.borrow().plain_items().map(|list| {
                            (0..items.len())
                                .map(|i| list.get(i).cloned().unwrap_or(V::Undef))
                                .collect::<Vec<V>>()
                        }),
                        _ => None,
                    };
                    if let Some(values) = direct {
                        for (item, x) in items.iter().zip(values) {
                            bind_item(item, x)?;
                        }
                        return Ok(());
                    }
                }
                it.destructure(
                    &v,
                    items.len(),
                    rest.is_some(),
                    |i, fetch| {
                        // A place (`o[k]`) is worked out before the value is read, as JavaScript does.
                        let place = match pats[i] {
                            Some(p) => it.target_place(p, cx)?,
                            None => None,
                        };
                        let x = fetch()?;
                        match (place, &items[i]) {
                            (Some((o, k)), Some((def, _))) => {
                                let x = match (def, &x) {
                                    (Some(d), V::Undef) => d(it, cx)?,
                                    _ => x,
                                };
                                it.set_rc(&o, &k, x)
                            }
                            _ => bind_item(&items[i], x),
                        }
                    },
                    |collect| {
                        let place = match rest_pat {
                            Some(p) => it.target_place(p, cx)?,
                            None => None,
                        };
                        match (&rest, place) {
                            (_, Some((o, k))) => it.set_rc(&o, &k, V::Obj(O::new(Kind::Array(collect()?), None))),
                            (Some(bind), None) => bind(it, cx, V::Obj(O::new(Kind::Array(collect()?), None))),
                            (None, None) => Ok(()),
                        }
                    },
                )
            })
        }
    }
}

/// The name a `...rest` of a pattern binds: by name, as `Interp::bind` binds it, since the loader does not place it.
fn rest_name(n: &Str, declare: bool) -> Bind {
    let n = n.clone();
    if declare {
        return Box::new(move |_, cx, v| {
            cx.scope.declare(&n, v);
            Ok(())
        });
    }
    Box::new(move |it, cx, v| {
        if cx.scope.assign(&n, v) {
            Ok(())
        } else {
            Err(it.name_error(&cx.scope, &n))
        }
    })
}

thread_local! {
    /// Whether the body being made is a generator's.
    static GENERATOR: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Whether `e`, in a generator's body, may stop it: it holds a `yield`, or an `await` (which stops an `async`
/// generator's body). A function written inside it is its own body and does not count; a class may hold either
/// in a computed key or its `extends`, and counts.
fn suspends(e: &E) -> bool {
    let any = |list: &[E]| list.iter().any(suspends);
    match e {
        E::Yield { .. } | E::Await { .. } | E::Class { .. } => true,
        E::Fn { .. }
        | E::Lit { .. }
        | E::Undef
        | E::Untranslated { .. }
        | E::This
        | E::Super
        | E::Global { .. }
        | E::Host { .. }
        | E::React { .. }
        | E::Regex(_)
        | E::BigInt { .. }
        | E::Ns { .. }
        | E::Var { .. }
        | E::Ref { .. } => false,
        E::Get { o, p, .. } => suspends(o) || suspends(p),
        E::Call { f, a, .. } | E::New { f, a } => suspends(f) || any(a),
        E::SuperCall { a } => any(a),
        E::Cond { c, t, e } => suspends(c) || suspends(t) || suspends(e),
        E::Un { a, .. } => suspends(a),
        E::Update { t, .. } | E::Delete { t } => suspends(t),
        E::Seq { items } | E::Arr { items } | E::Chain { items, .. } => any(items),
        E::Assign { t, v, .. } => suspends(t) || suspends(v),
        E::Logic { a, b, .. } | E::Bin { a, b, .. } => suspends(a) || suspends(b),
        E::Obj { props } => any(props),
        E::Prop { key, v } => suspends(key) || suspends(v),
        E::Getter { key, .. } | E::Setter { key, .. } => suspends(key),
        E::Spread { v } => suspends(v),
        E::El(el) => suspends(&el.ty) || any(&el.props) || any(&el.children),
        E::Tpl { parts } => parts.iter().any(|p| matches!(p, TplPart::Expr(e) if suspends(e))),
        E::Import { a, ns } => any(a) || ns.as_deref().is_some_and(suspends),
        E::Pattern { pat } => pat_suspends(pat),
    }
}

fn pat_suspends(p: &Pat) -> bool {
    match p {
        Pat::Id { .. } => false,
        Pat::Target { t } => suspends(t),
        Pat::Obj { props, rp, .. } => {
            props.iter().any(|p| {
                p.computed.as_ref().is_some_and(suspends)
                    || p.def.as_ref().is_some_and(suspends)
                    || pat_suspends(&p.pat)
            }) || rp.as_deref().is_some_and(pat_suspends)
        }
        Pat::Arr { items, rp, .. } => {
            items
                .iter()
                .flatten()
                .any(|i| i.def.as_ref().is_some_and(suspends) || pat_suspends(&i.pat))
                || rp.as_deref().is_some_and(pat_suspends)
        }
    }
}

/// An expression a generator's body may stop in, evaluated so that every operand it has worked out is kept where
/// the collector reaches it while the body is stopped (see `generator::Held`).
fn held(e: &E) -> Ex {
    let e = keep(e);
    Box::new(move |it, cx| {
        let region = it.held.begin(it.depth.get(), &cx.scope);
        let r = it.eval(e, cx);
        it.held.end(region);
        r
    })
}

/// Whether `e` is compiled as [`held`]: in a generator's body, when it may stop it.
#[inline]
fn is_held(e: &E) -> bool {
    GENERATOR.with(|g| g.get()) && suspends(e)
}

fn fallback(e: &E) -> Ex {
    let e = keep(e);
    Box::new(move |it, cx| it.eval(e, cx))
}

/// An operand: a variable or a constant is read in place, anything else through its closure.
enum Opd {
    Var(&'static E, &'static Str, &'static Resolved),
    Lit(V),
    This,
    /// A module value, read from its place once it has been made.
    Ref(&'static OnceCell<usize>, &'static str),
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
            E::Undef => Opd::Lit(V::Undef),
            E::This => Opd::This,
            E::Ref { id, g } => Opd::Ref(g, id),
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
            Opd::Ref(g, id) => {
                if let Some(&i) = g.get() {
                    if let Some(v) = &it.globals.borrow()[i] {
                        return Ok(v.clone());
                    }
                }
                it.global(id)
            }
            Opd::Ex(f) => f(it, cx),
        }
    }

    /// A variable or a constant, read without any effect: `None` where reading it would need the full lookup.
    #[inline(always)]
    fn pure(&self, cx: &Cx) -> Option<V> {
        match self {
            Opd::Var(_, n, r) => cx.scope.get_resolved(r, n),
            Opd::Lit(v) => Some(v.clone()),
            _ => None,
        }
    }
}

/// `t op= v` as `eval_inner` runs it: the current value, then the right side, then the write.
fn compound(
    it: &Interp<'_>,
    cx: &Cx,
    cur: &Opd,
    value: &Opd,
    op: &Op,
    t: &E,
    resolved: Option<(&Str, &Resolved)>,
) -> R<V> {
    let place = match resolved {
        Some(_) => None,
        None => it.member(t, cx)?,
    };
    let mut c = match &place {
        Some(_) => it.read_place(&place, t, cx)?,
        None => cur.get(it, cx)?,
    };
    let rhs = value.get(it, cx)?;
    if let (V::Str(x), V::Str(y), OpCode::Add, Some((n, r))) = (&c, &rhs, op.bin, resolved) {
        // The variable lets go of the string it is about to be given again, longer. No code of the program runs in
        // between, and what could fail is asked first.
        if x.len() >= ADDED_TO && it.string_size(x.len() + y.len()).is_ok() && cx.scope.set_resolved(r, n, V::Undef) {
            if !append(it, &mut c, y)? {
                c = it.binary("+", c, rhs)?;
            }
            set_var(it, t, &cx.scope, n, r, c.clone(), cx)?;
            return Ok(c);
        }
    }
    let v = match (&c, &rhs) {
        (V::Num(x), V::Num(y)) if num_binary(op.bin, *x, *y).is_some() => num_binary(op.bin, *x, *y).unwrap(),
        (V::Str(x), V::Str(y)) if op.bin == OpCode::Add => join(it, x, y)?,
        _ => it.binary(&op[..op.len() - 1], c, rhs)?,
    };
    match resolved {
        Some((n, r)) => set_var(it, t, &cx.scope, n, r, v.clone(), cx)?,
        None => it.write_place(place, t, v.clone(), cx)?,
    }
    Ok(v)
}

/// A variable the loader resolved, read from its slot.
fn var(e: &'static E, n: &'static Str, r: &'static Resolved) -> Ex {
    Box::new(move |it, cx| match cx.scope.get_resolved(r, n) {
        Some(v) => Ok(v),
        None => it.eval_full(e, cx),
    })
}

fn set_var(it: &Interp<'_>, t: &E, scope: &Scope, n: &Str, r: &Resolved, v: V, cx: &Cx) -> R<()> {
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

/// What a place in the code that calls a method found the last time: on a receiver of this sort, this built-in.
///
/// A string, number or boolean, and an array, map, set, regular expression or date with no properties of its own
/// and the built-in prototype of its kind, all find a method by its name alone while no built-in prototype has
/// been changed (`Interp::prim_fast`); the place then calls it without looking for it again.
#[derive(Default)]
pub(crate) struct NativeSite(std::cell::Cell<Option<(u8, Group, &'static str)>>);

impl NativeSite {
    /// The sort of receiver whose built-in methods depend only on it, when `v` is one.
    #[inline]
    pub(crate) fn sort(v: &V) -> Option<u8> {
        match v {
            V::Str(_) => Some(1),
            V::Num(_) => Some(2),
            V::Bool(_) => Some(3),
            V::Obj(o) => {
                let d = o.0.borrow();
                if d.proto.is_some() || d.bare() || !d.props.is_empty() {
                    return None;
                }
                match d.kind {
                    Kind::Array(_) => Some(10),
                    Kind::Map(_) => Some(11),
                    Kind::Set(_) => Some(12),
                    Kind::Regex(..) => Some(13),
                    Kind::Date(_) => Some(14),
                    _ => None,
                }
            }
            _ => None,
        }
    }

    #[inline]
    pub(crate) fn get(&self, it: &Interp<'_>, receiver: &V) -> Option<(Group, &'static str)> {
        let (sort, group, name) = self.0.get()?;
        (it.prim_fast() && Self::sort(receiver) == Some(sort)).then_some((group, name))
    }

    /// Remembers the built-in `method` answered for this receiver.
    pub(crate) fn fill(&self, receiver: &V, name: &'static str) {
        if let Some(sort) = Self::sort(receiver) {
            self.0.set(Some((sort, Group::of(name), name)));
        }
    }
}

/// What a place in the code that calls a member of a built-in function found the last time (`Array.isArray`,
/// `Object.keys`): the built-in named after both. The place calls it without the lookup while the receiver is
/// the same built-in and its property of that name is still that built-in, or it has none and the member is
/// still made from the names.
#[derive(Default)]
pub(crate) struct StaticSite(std::cell::Cell<Option<(&'static str, Group, &'static str)>>);

impl StaticSite {
    #[inline]
    pub(crate) fn get<K: super::props::KeyRef + ?Sized>(&self, receiver: &V, key: &K) -> Option<(Group, &'static str)> {
        let (owner, group, name) = self.0.get()?;
        let V::Obj(o) = receiver else { return None };
        let d = o.0.borrow();
        match d.kind {
            Kind::Native(n, _) if std::ptr::eq(n, owner) || n == owner => {}
            _ => return None,
        }
        match d.props.get(key) {
            // A key it has none of, unless it was deleted: read from the names, as `get_from` reads it.
            None if d.attrs.is_none() || d.stored_attr(key.text()) == 0 => Some((group, name)),
            None => None,
            Some(Slot::Data(V::Obj(f))) => match f.0.borrow().kind {
                Kind::Native(n, None) if std::ptr::eq(n, name) || n == name => Some((group, name)),
                _ => None,
            },
            Some(_) => None,
        }
    }

    /// Remembers `value`, read as `receiver[key]`, when it is the built-in named after both.
    pub(crate) fn fill(&self, receiver: &V, key: &str, value: &V) {
        let (V::Obj(r), V::Obj(f)) = (receiver, value) else {
            return;
        };
        let Kind::Native(owner, _) = r.0.borrow().kind else {
            return;
        };
        let Kind::Native(name, None) = f.0.borrow().kind else {
            return;
        };
        let named = name.len() == owner.len() + 1 + key.len()
            && name.starts_with(owner)
            && name.as_bytes()[owner.len()] == b'.'
            && name.ends_with(key);
        if named {
            self.0.set(Some((owner, Group::of(name), name)));
        }
    }
}

/// The arguments of a call of a built-in, which reads them where they are: up to four kept on the stack.
#[inline]
fn run_args_small(list: &[Opd], it: &Interp<'_>, cx: &Cx) -> R<smallvec::SmallVec<[V; 4]>> {
    let mut out = smallvec::SmallVec::with_capacity(list.len());
    for a in list {
        out.push(a.get(it, cx)?);
    }
    Ok(out)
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
fn literal_key(p: &E) -> Option<Str> {
    match p {
        E::Lit(Lit::Prim(V::Str(s))) => Some(s.clone()),
        _ => None,
    }
}

pub fn expr(e: &E) -> Ex {
    let e = keep(e);
    if is_held(e) {
        return held(e);
    }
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
            if let Some((arg, name, ne)) = type_test(op.code, a, b) {
                return Box::new(move |it, cx| Ok(V::Bool((arg.get(it, cx)? == &*name) != ne)));
            }
            let (a, b) = (Opd::of(a), Opd::of(b));
            let code = op.code;
            if matches!(code, OpCode::StrictEq | OpCode::StrictNe) {
                let ne = code == OpCode::StrictNe;
                return Box::new(move |it, cx| {
                    let l = a.get(it, cx)?;
                    let r = b.get(it, cx)?;
                    Ok(V::Bool(strict_eq(&l, &r) != ne))
                });
            }
            arith(a, b, op)
        }
        E::Un { op, a } if &**op == "typeof" => {
            let a = TypeOf::of(a);
            Box::new(move |it, cx| Ok(V::Str(type_name(a.get(it, cx)?))))
        }
        E::Un { op, a } if matches!(&**op, "-" | "+" | "~") => {
            let a = Opd::of(a);
            match &**op {
                "-" => Box::new(move |it, cx| match a.get(it, cx)? {
                    V::Num(n) => Ok(V::Num(-n)),
                    v => it.negate(&v),
                }),
                "+" => Box::new(move |it, cx| {
                    Ok(V::Num(match a.get(it, cx)? {
                        V::Num(n) => n,
                        v => it.to_num(&v)?,
                    }))
                }),
                _ => Box::new(move |it, cx| {
                    let v = it.to_primitive_number(&a.get(it, cx)?)?;
                    match it.bigint_not(&v) {
                        Some(b) => Ok(b),
                        None => Ok(V::Num(!(to_i32(it.to_num(&v)?)) as f64)),
                    }
                }),
            }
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
            let (c, t, e) = (test(c), Opd::of(t), Opd::of(e));
            Box::new(move |it, cx| if c(it, cx)? { t.get(it, cx) } else { e.get(it, cx) })
        }
        E::Un { op, a } if op.code == OpCode::Not => {
            let a = test(a);
            Box::new(move |it, cx| Ok(V::Bool(!a(it, cx)?)))
        }
        E::Update { op, prefix, t } => {
            let (E::Var { n, r }, Some(_)) = (&**t, t_resolved(t)) else {
                // Any other place: read, converted to a number, and written back, as `eval_full` does.
                let inc = op.code == OpCode::Inc;
                let prefix = *prefix;
                return Box::new(move |it, cx| {
                    let place = it.member(t, cx)?;
                    let (old, new) = it.step(&it.read_place(&place, t, cx)?, inc)?;
                    it.write_place(place, t, new.clone(), cx)?;
                    Ok(if prefix { new } else { old })
                });
            };
            let inc = op.code == OpCode::Inc;
            let prefix = *prefix;
            let r = r.get().unwrap();
            Box::new(move |it, cx| {
                // A number in its slot is changed where it lies: what reading it and writing it back would do.
                if let Some(t) = cx.scope.target(r) {
                    if let Some(V::Num(x)) = &mut t.slots.borrow_mut()[r.slot as usize] {
                        let old = *x;
                        *x = if inc { old + 1.0 } else { old - 1.0 };
                        return Ok(V::Num(if prefix { *x } else { old }));
                    }
                }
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
                        let place = it.member(t, cx)?;
                        let v = value(it, cx)?;
                        it.write_place(place, t, v.clone(), cx)?;
                        Ok(v)
                    }),
                };
            }
            let cur = Opd::of(t);
            let value = Opd::of(v);
            let bin = op.bin;
            // `t += i`, `h ^= 1`: a number variable changed by a number read without side effects, in its slot.
            if let (Some((_, r)), Opd::Var(..) | Opd::Lit(_)) = (resolved, &value) {
                return Box::new(move |it, cx| {
                    if let Some(t) = cx.scope.target(r) {
                        let held = match t.slots.borrow()[r.slot as usize] {
                            Some(V::Num(x)) => Some(x),
                            _ => None,
                        };
                        if let Some(x) = held {
                            if let Some(V::Num(y)) = value.pure(cx) {
                                if let Some(v) = num_binary(bin, x, y) {
                                    t.slots.borrow_mut()[r.slot as usize] = Some(v.clone());
                                    return Ok(v);
                                }
                            }
                        }
                    }
                    compound(it, cx, &cur, &value, op, t, resolved)
                });
            }
            Box::new(move |it, cx| compound(it, cx, &cur, &value, op, t, resolved))
        }
        E::Assign { op, t, v } => {
            let cur = Opd::of(t);
            let value = expr(v);
            let code = match &**op {
                "&&=" => OpCode::And,
                "||=" => OpCode::Or,
                _ => OpCode::Nullish,
            };
            Box::new(move |it, cx| {
                let place = it.member(t, cx)?;
                let c = match &place {
                    Some(_) => it.read_place(&place, t, cx)?,
                    None => cur.get(it, cx)?,
                };
                let keep = match code {
                    OpCode::And => !c.truthy(),
                    OpCode::Or => c.truthy(),
                    _ => !c.is_nullish(),
                };
                if keep {
                    return Ok(c);
                }
                let v = value(it, cx)?;
                it.write_place(place, t, v.clone(), cx)?;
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
                    let cache = PropCache::new(&k);
                    Box::new(move |it, cx| {
                        let b = base.get(it, cx)?;
                        if let V::Obj(ob) = &b {
                            if let Some(v) = ob.cached_get(&cache) {
                                return Ok(v);
                            }
                            if let Some(v) = cache.get_and_fill(ob, &k) {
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
        // Optional links, spread arguments, and callees the plain call below does not make: as `eval_chain` runs them.
        E::Call { f, a, opt, chain } if *opt || *chain || !plain_call(f, a) => chain_value(e),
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
                    let cache = PropCache::new(&key);
                    let site = NativeSite::default();
                    let statics = StaticSite::default();
                    Box::new(move |it, cx| {
                        let b = base.get(it, cx)?;
                        if let Some((group, n)) = site.get(it, &b).or_else(|| statics.get(&b, &key)) {
                            let args = run_args_small(&list, it, cx)?;
                            return it.call_native_in(group, n, b, &args);
                        }
                        let func = match it.method_cached(&b, &key, &cache)? {
                            Callee::Value(v) => {
                                statics.fill(&b, &key, &v);
                                v
                            }
                            Callee::Native(n) => {
                                site.fill(&b, n);
                                let args = run_args_small(&list, it, cx)?;
                                return it.call_native(n, b, &args);
                            }
                        };
                        if !matches!(func, V::Obj(_)) {
                            return it.not_a_method(o, &b, &key, &func);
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
                            return it.not_callable(f, &fv, "function");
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
        E::Obj { props } if props.iter().any(|p| matches!(p, E::Spread { .. })) => {
            // Spreads and keys written in the code, in order: `{ ...base, key: value }`.
            let mut parts: Vec<(Option<Str>, Ex, usize)> = Vec::with_capacity(props.len());
            for (i, p) in props.iter().enumerate() {
                // How many keys come after this part: room made for them when a spread copies a whole object.
                let after = props[i + 1..].iter().filter(|p| matches!(p, E::Prop { .. })).count();
                match p {
                    E::Spread { v } => parts.push((None, expr(v), after)),
                    E::Prop { key, v } => {
                        let Some(k) = literal_key(key) else { return fallback(e) };
                        parts.push((Some(k), expr(v), after));
                    }
                    _ => return fallback(e),
                }
            }
            Box::new(move |it, cx| {
                let o = O::new(Kind::Plain, None);
                for (key, v, after) in parts.iter() {
                    let value = v(it, cx)?;
                    match key {
                        None => it.copy_props_room(&value, &o, *after)?,
                        Some(k) => {
                            o.0.borrow_mut().props.insert(k.clone(), Slot::Data(value));
                        }
                    }
                }
                Ok(V::Obj(o))
            })
        }
        E::Obj { props } => {
            // Distinct keys written in the code, each with a plain value: made in one pass, without looking for
            // a key the object cannot have yet.
            let mut keys: Vec<Str> = Vec::with_capacity(props.len());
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
            // Every object made here has the same keys in the same order: one shape, found the first time.
            let shape = std::cell::OnceCell::new();
            Box::new(move |it, cx| {
                let mut slots = Vec::with_capacity(keys.len());
                for v in values.iter() {
                    slots.push(Slot::Data(v(it, cx)?));
                }
                let props = match shape.get_or_init(|| super::props::shape_of(&keys)) {
                    Some(s) => Props::with_shape(s.clone(), slots),
                    None => {
                        let mut props = Props::default();
                        for (k, v) in keys.iter().zip(slots) {
                            props.push_new(k.clone(), v);
                        }
                        props
                    }
                };
                Ok(V::Obj(O::with_props(props)))
            })
        }
        _ => other(e),
    }
}

/// The forms after the commonest ones: each as `eval_full` runs it.
fn other(e: &'static E) -> Ex {
    match e {
        E::Get { .. } => chain_value(e),
        E::Arr { items } => {
            let items = Args::of(items);
            Box::new(move |it, cx| Ok(V::Obj(O::new(Kind::Array(items.run(it, cx)?), None))))
        }
        E::Ref { .. } => {
            let r = Opd::of(e);
            Box::new(move |it, cx| r.get(it, cx))
        }
        E::Global { n } => Box::new(move |it, _| Ok(it.global_value(n))),
        E::Host { n } => Box::new(move |it, _| Ok(it.host_value(n))),
        E::React { n } => Box::new(move |it, _| Ok(it.react_value(n))),
        E::Seq { items } => {
            let items: Box<[Ex]> = items.iter().map(expr).collect();
            Box::new(move |it, cx| {
                let mut last = V::Undef;
                for i in items.iter() {
                    last = i(it, cx)?;
                }
                Ok(last)
            })
        }
        E::Fn { func } => Box::new(move |it, cx| Ok(it.closure(func, cx))),
        // A literal makes a new object each time it runs, around the same compiled pattern: the pattern is kept here
        // after the first, so later runs neither look it up nor copy its text.
        E::Regex(re) => {
            let (src, flags) = (&re.src, &re.flags);
            let made: OnceCell<(Rc<Re>, Str, Str)> = OnceCell::new();
            Box::new(move |it, _| {
                if let Some((re, s, f)) = made.get() {
                    return Ok(V::Obj(O::new(
                        super::value::Rx::kind(re.clone(), s.clone(), f.clone()),
                        None,
                    )));
                }
                let v = it.regex_from(src, flags, true)?;
                if let V::Obj(o) = &v {
                    if let Kind::Regex(rx) = &o.0.borrow().kind {
                        let _ = made.set((rx.re.clone(), rx.src.clone(), rx.flags.clone()));
                    }
                }
                Ok(v)
            })
        }
        E::Tpl { parts } => {
            let text: usize = parts
                .iter()
                .map(|p| match p {
                    TplPart::Text(t) => t.len(),
                    TplPart::Expr(_) => 0,
                })
                .sum();
            let parts: Box<[Part]> = parts
                .iter()
                .map(|p| match p {
                    TplPart::Text(t) => Part::Text(keep(t.as_str())),
                    TplPart::Expr(e) => Part::Expr(Opd::of(e)),
                })
                .collect();
            Box::new(move |it, cx| {
                let mut out = String::with_capacity(text);
                for (at, p) in parts.iter().enumerate() {
                    match p {
                        Part::Text(t) => out.push_str(t),
                        Part::Expr(e) => {
                            match e.get(it, cx)? {
                                V::Str(s) => out.push_str(&s),
                                V::Num(n) => push_num(&mut out, n),
                                v => match super::value::wtf_of(&v) {
                                    Some(w) => return tpl_units(it, cx, &out, &w, &parts[at + 1..]),
                                    None => out.push_str(&it.to_str(&v)?),
                                },
                            }
                            it.string_size(out.len())?;
                        }
                    }
                }
                it.string_size(out.len())?;
                Ok(V::Str(Str::from(out)))
            })
        }
        E::New { f, a } => {
            let func = Opd::of(f);
            let list = Args::of(a);
            Box::new(move |it, cx| {
                let fv = func.get(it, cx)?;
                // Named as JavaScript names it (`Foo is not a constructor`), so the failing line can be found.
                if !matches!(fv, V::Obj(_)) {
                    return it.not_callable(f, &fv, "constructor");
                }
                let args = list.run(it, cx)?;
                it.construct(&fv, args)
            })
        }
        E::Delete { t } => match &**t {
            E::Get { o, p, .. } => {
                let (o, p) = (Opd::of(o), Opd::of(p));
                Box::new(move |it, cx| {
                    let o = o.get(it, cx)?;
                    let k = it.key(&p.get(it, cx)?)?;
                    it.delete_value(&o, &k)
                })
            }
            _ => Box::new(|_, _| Ok(V::Bool(true))),
        },
        E::Await { v } => {
            let v = expr(v);
            Box::new(move |it, cx| {
                let value = v(it, cx)?;
                it.await_any(value)
            })
        }
        _ => fallback(e),
    }
}

/// A condition: whether an expression's value is truthy, worked out without making the value where its form
/// allows (a comparison, `typeof`, `!`, `&&` and `||`).
type Test = Box<dyn Fn(&Interp<'_>, &Cx) -> R<bool>>;

fn test(e: &E) -> Test {
    let e = keep(e);
    if is_held(e) {
        let x = held(e);
        return Box::new(move |it, cx| Ok(x(it, cx)?.truthy()));
    }
    match e {
        E::Un { op, a } if op.code == OpCode::Not => {
            let a = test(a);
            Box::new(move |it, cx| Ok(!a(it, cx)?))
        }
        // `a && b` is truthy when both are, `a || b` when either is: the value it picks is the one tested.
        E::Logic { op, a, b } if op.code == OpCode::And => {
            let (a, b) = (test(a), test(b));
            Box::new(move |it, cx| Ok(a(it, cx)? && b(it, cx)?))
        }
        E::Logic { op, a, b } if op.code == OpCode::Or => {
            let (a, b) = (test(a), test(b));
            Box::new(move |it, cx| Ok(a(it, cx)? || b(it, cx)?))
        }
        E::Bin { op, a, b } if matches!(op.code, OpCode::StrictEq | OpCode::StrictNe) => {
            if let Some((arg, name, ne)) = type_test(op.code, a, b) {
                return Box::new(move |it, cx| Ok((arg.get(it, cx)? == &*name) != ne));
            }
            let (a, b) = (Opd::of(a), Opd::of(b));
            let ne = op.code == OpCode::StrictNe;
            Box::new(move |it, cx| {
                let l = a.get(it, cx)?;
                let r = b.get(it, cx)?;
                Ok(strict_eq(&l, &r) != ne)
            })
        }
        _ => {
            let x = Opd::of(e);
            Box::new(move |it, cx| Ok(x.get(it, cx)?.truthy()))
        }
    }
}

/// A binary operator, its case for two numbers made for that operator alone, as `num_binary` computes it.
fn arith(a: Opd, b: Opd, op: &'static Op) -> Ex {
    match op.code {
        OpCode::Add => num_op(a, b, op, |x, y| V::Num(x + y)),
        OpCode::Sub => num_op(a, b, op, |x, y| V::Num(x - y)),
        OpCode::Mul => num_op(a, b, op, |x, y| V::Num(x * y)),
        OpCode::Div => num_op(a, b, op, |x, y| V::Num(x / y)),
        OpCode::Rem => num_op(a, b, op, |x, y| V::Num(x % y)),
        OpCode::Lt => num_op(a, b, op, |x, y| V::Bool(x < y)),
        OpCode::Gt => num_op(a, b, op, |x, y| V::Bool(x > y)),
        OpCode::Le => num_op(a, b, op, |x, y| V::Bool(x <= y)),
        OpCode::Ge => num_op(a, b, op, |x, y| V::Bool(x >= y)),
        OpCode::Eq => num_op(a, b, op, |x, y| V::Bool(x == y)),
        OpCode::Ne => num_op(a, b, op, |x, y| V::Bool(x != y)),
        OpCode::BitAnd => num_op(a, b, op, |x, y| V::Num((to_i32(x) & to_i32(y)) as f64)),
        OpCode::BitOr => num_op(a, b, op, |x, y| V::Num((to_i32(x) | to_i32(y)) as f64)),
        OpCode::BitXor => num_op(a, b, op, |x, y| V::Num((to_i32(x) ^ to_i32(y)) as f64)),
        OpCode::Shl => num_op(a, b, op, |x, y| V::Num(to_i32(x).wrapping_shl(to_u32(y) & 31) as f64)),
        OpCode::Shr => num_op(a, b, op, |x, y| V::Num((to_i32(x) >> (to_u32(y) & 31)) as f64)),
        OpCode::UShr => num_op(a, b, op, |x, y| V::Num((to_u32(x) >> (to_u32(y) & 31)) as f64)),
        _ => Box::new(move |it, cx| {
            let l = a.get(it, cx)?;
            let r = b.get(it, cx)?;
            it.binary(op, l, r)
        }),
    }
}

fn num_op(a: Opd, b: Opd, op: &'static Op, f: impl Fn(f64, f64) -> V + 'static) -> Ex {
    Box::new(move |it, cx| {
        let l = a.get(it, cx)?;
        let r = b.get(it, cx)?;
        if let (V::Num(x), V::Num(y)) = (&l, &r) {
            return Ok(f(*x, *y));
        }
        not_numbers(it, op, l, r)
    })
}

/// An operator on anything but two numbers. Two strings are joined without converting either.
#[inline(never)]
fn not_numbers(it: &Interp<'_>, op: &Op, l: V, r: V) -> R<V> {
    if let (V::Str(x), V::Str(y)) = (&l, &r) {
        if op.code == OpCode::Add {
            return join(it, x, y);
        }
    }
    it.binary(op, l, r)
}

/// The rest of a template literal once a part is a string with a lone surrogate on: joined by code units.
#[cold]
#[inline(never)]
fn tpl_units(it: &Interp<'_>, cx: &Cx, done: &str, wtf: &[u16], rest: &[Part]) -> R<V> {
    let mut u: Vec<u16> = done.encode_utf16().collect();
    u.extend_from_slice(wtf);
    for p in rest {
        match p {
            Part::Text(t) => u.extend(t.encode_utf16()),
            Part::Expr(e) => {
                let v = e.get(it, cx)?;
                match super::value::wtf_of(&v) {
                    Some(w) => u.extend_from_slice(&w),
                    None => u.extend(it.to_str(&v)?.encode_utf16()),
                }
            }
        }
        it.string_size(u.len() * 2)?;
    }
    Ok(V::from_units(&u))
}

/// A text shorter than this is joined by copying it.
const ADDED_TO: usize = 1024;

/// `x + y` written over `x`, when `x` is a long string nothing else holds; returns whether it was.
#[inline]
pub(crate) fn append(it: &Interp<'_>, x: &mut V, y: &str) -> R<bool> {
    match x {
        V::Str(s) if s.len() >= ADDED_TO => {
            it.string_size(s.len() + y.len())?;
            Ok(s.append(y))
        }
        _ => Ok(false),
    }
}

/// Two strings joined, as `binary` joins them for `+`.
pub(crate) fn join(it: &Interp<'_>, x: &str, y: &str) -> R<V> {
    it.string_size(x.len() + y.len())?;
    Ok(V::Str(super::value::concat(x, y)))
}

/// A whole number below 1e15 written in `buf`, as `to_str` writes it; `None` for any other number.
pub(crate) fn whole_text(n: f64, buf: &mut [u8; 20]) -> Option<&str> {
    if !(n.fract() == 0.0 && n.abs() < 1e15) {
        return None;
    }
    let mut v = (n as i64).unsigned_abs();
    let mut at = buf.len();
    loop {
        at -= 1;
        buf[at] = b'0' + (v % 10) as u8;
        v /= 10;
        if v == 0 {
            break;
        }
    }
    if n < 0.0 {
        at -= 1;
        buf[at] = b'-';
    }
    // SAFETY: ASCII digits and a sign.
    Some(unsafe { std::str::from_utf8_unchecked(&buf[at..]) })
}

/// A number written into a string as `to_str` writes it; a whole number directly, without a string of its own.
pub(crate) fn push_num(out: &mut String, n: f64) {
    let mut buf = [0u8; 20];
    if let Some(t) = whole_text(n, &mut buf) {
        out.push_str(t);
    } else {
        out.push_str(&num_to_str(n));
    }
}

/// A part of a template literal.
enum Part {
    Text(&'static str),
    Expr(Opd),
}

/// What `typeof` is asked about: a variable is looked up without failing when it was never declared.
enum TypeOf {
    Var(&'static Str, &'static OnceCell<Resolved>),
    Opd(Opd),
}

impl TypeOf {
    fn of(a: &E) -> TypeOf {
        match keep(a) {
            E::Var { n, r } => TypeOf::Var(n, r),
            a => TypeOf::Opd(Opd::of(a)),
        }
    }

    #[inline]
    fn get(&self, it: &Interp<'_>, cx: &Cx) -> R<&'static str> {
        Ok(match self {
            TypeOf::Var(n, r) => {
                let v = r
                    .get()
                    .map_or_else(|| cx.scope.lookup(n), |r| cx.scope.get_resolved(r, n));
                match v {
                    Some(v) => v.type_of(),
                    // A name in its temporal dead zone throws, as a read does.
                    None if cx.scope.uninitialised(n) => return Err(it.name_error(&cx.scope, n)),
                    None => "undefined",
                }
            }
            TypeOf::Opd(a) => a.get(it, cx)?.type_of(),
        })
    }
}

/// `typeof x === "string"` and its kin: the answer compared with the name, without making the answer's string.
/// Gives what is asked about, the name, and whether the operator is a "not equal".
fn type_test(code: OpCode, a: &E, b: &E) -> Option<(TypeOf, Str, bool)> {
    if !matches!(code, OpCode::StrictEq | OpCode::StrictNe | OpCode::Eq | OpCode::Ne) {
        return None;
    }
    let (arg, name) = match (a, b) {
        (E::Un { op, a }, E::Lit(Lit::Prim(V::Str(s)))) | (E::Lit(Lit::Prim(V::Str(s))), E::Un { op, a })
            if &**op == "typeof" =>
        {
            (a, s.clone())
        }
        _ => return None,
    };
    Some((TypeOf::of(arg), name, matches!(code, OpCode::StrictNe | OpCode::Ne)))
}

/// A list of arguments or array items, some of them spread.
enum Arg {
    One(Opd),
    Spread(Opd),
}

struct Args(Box<[Arg]>);

impl Args {
    fn of(list: &[E]) -> Args {
        Args(
            list.iter()
                .map(|a| match a {
                    E::Spread { v } => Arg::Spread(Opd::of(v)),
                    a => Arg::One(Opd::of(a)),
                })
                .collect(),
        )
    }

    fn run(&self, it: &Interp<'_>, cx: &Cx) -> R<Vec<V>> {
        let mut out = Vec::with_capacity(self.0.len());
        for a in self.0.iter() {
            match a {
                Arg::One(x) => out.push(x.get(it, cx)?),
                Arg::Spread(x) => out.extend(it.iterate(&x.get(it, cx)?)?),
            }
        }
        Ok(out)
    }
}

/// Whether a call is one the plain call branch of `expr` makes itself: no spread, and a callee that is a value or
/// a method named in the code.
fn plain_call(f: &E, a: &[E]) -> bool {
    if a.iter().any(|a| matches!(a, E::Spread { .. })) {
        return false;
    }
    match f {
        E::Get {
            o,
            p,
            opt: false,
            chain: false,
        } if !matches!(**o, E::Super) => literal_key(p).is_some(),
        E::Get { .. } | E::Call { .. } | E::Super => false,
        _ => true,
    }
}

/// A link of a property chain: `None` when an optional link before it found a nullish value and the whole chain
/// is `undefined`.
type Ch = Box<dyn Fn(&Interp<'_>, &Cx) -> R<Option<V>>>;

fn chain_value(e: &E) -> Ex {
    let c = chain(e);
    Box::new(move |it, cx| Ok(c(it, cx)?.unwrap_or(V::Undef)))
}

/// What a link reads from: the link before it, when that is part of the same chain, or any value.
fn link_base(o: &E, chained: bool) -> Ch {
    if chained && matches!(o, E::Get { .. } | E::Call { .. }) {
        return chain(o);
    }
    let o = Opd::of(o);
    Box::new(move |it, cx| o.get(it, cx).map(Some))
}

/// `Interp::eval_chain`, made ready to run.
fn chain(e: &E) -> Ch {
    let e = keep(e);
    match e {
        E::Get { o, p, opt, chain } => {
            let base = link_base(o, *chain);
            let key = Opd::of(p);
            let opt = *opt;
            if matches!(**o, E::Super) {
                return Box::new(move |it, cx| {
                    let Some(b) = base(it, cx)? else { return Ok(None) };
                    if opt && b.is_nullish() {
                        return Ok(None);
                    }
                    let k = it.key(&key.get(it, cx)?)?;
                    Ok(Some(it.get_from(&b, &k, &cx.this)?))
                });
            }
            Box::new(move |it, cx| {
                let Some(b) = base(it, cx)? else { return Ok(None) };
                if opt && b.is_nullish() {
                    return Ok(None);
                }
                let k = key.get(it, cx)?;
                if let (V::Obj(ob), V::Str(k)) = (&b, &k) {
                    if let Some(v) = ob.plain_get(k) {
                        return Ok(Some(v));
                    }
                }
                Ok(Some(it.get(&b, &k)?))
            })
        }
        E::Call { f, a, opt, chain } => {
            let list = Args::of(a);
            let opt = *opt;
            // A method call keeps the object as `this`.
            if let E::Get {
                o,
                p,
                opt: gopt,
                chain: gchain,
            } = &**f
            {
                let base = link_base(o, *gchain);
                let key = Opd::of(p);
                let gopt = *gopt;
                let is_super = matches!(**o, E::Super);
                return Box::new(move |it, cx| {
                    let Some(b) = base(it, cx)? else { return Ok(None) };
                    if gopt && b.is_nullish() {
                        return Ok(None);
                    }
                    let key = it.key(&key.get(it, cx)?)?;
                    let this = if is_super { cx.this.clone() } else { b.clone() };
                    let func = if is_super {
                        it.get_from(&b, &key, &cx.this)?
                    } else {
                        match it.method(&b, &key)? {
                            Callee::Value(v) => v,
                            // A built-in method is called as it is, without a function object made for it.
                            Callee::Native(n) => {
                                let args = list.run(it, cx)?;
                                return Ok(Some(it.call_native(n, this, &args)?));
                            }
                        }
                    };
                    if opt && func.is_nullish() {
                        return Ok(None);
                    }
                    if !matches!(func, V::Obj(_)) {
                        return it.not_a_method(o, &b, &key, &func);
                    }
                    let args = list.run(it, cx)?;
                    Ok(Some(it.call(&func, this, args)?))
                });
            }
            let func = link_base(f, *chain);
            Box::new(move |it, cx| {
                let Some(fv) = func(it, cx)? else { return Ok(None) };
                if opt && fv.is_nullish() {
                    return Ok(None);
                }
                if !matches!(fv, V::Obj(_)) {
                    return it.not_callable(f, &fv, "function");
                }
                let args = list.run(it, cx)?;
                Ok(Some(it.call(&fv, V::Undef, args)?))
            })
        }
        _ => {
            let x = expr(e);
            Box::new(move |it, cx| x(it, cx).map(Some))
        }
    }
}

fn t_resolved(t: &E) -> Option<()> {
    match t {
        E::Var { r, .. } => r.get().map(|_| ()),
        _ => None,
    }
}
