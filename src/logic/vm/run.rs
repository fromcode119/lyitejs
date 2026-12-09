//! The machine's loop: each instruction does what the compiled closure for its form does, through the same
//! helpers.

use crate::logic::jstr::Str;
use std::rc::Rc;

use super::{Code, Exit, Pending, I, K, NONE};
use crate::logic::compile::{join, push_num, Body};
use crate::logic::generator::Iter;
use crate::logic::interp::{num_binary, to_i32, type_name, Callee, Ctl, Cx, Interp, R};
use crate::logic::ir::{OpCode, Pat};
use crate::logic::props::Props;
use crate::logic::value::{strict_eq, wtf_of, Kind, Resolved, Slot, O, V};

/// Takes the value out of a register.
#[inline(always)]
fn take(v: &mut V) -> V {
    std::mem::replace(v, V::Undef)
}

/// A call of `f` from the machine, with its arguments in registers (each taken by the call that keeps it).
/// The items of the array a call's arguments were gathered into.
fn items_of(list: &V) -> Vec<V> {
    match list {
        V::Obj(o) => match &o.0.borrow().kind {
            Kind::Array(items) => items.clone(),
            _ => Vec::new(),
        },
        _ => Vec::new(),
    }
}

pub(crate) fn call(it: &Interp<'_>, f: &V, this: V, args: &mut [V]) -> R<V> {
    enum Target {
        Closure(Rc<crate::logic::value::Closure>),
        Native(&'static str, Option<V>),
        Other,
    }
    let target = match f {
        V::Obj(o) => match &o.0.borrow().kind {
            Kind::Func(c) => Target::Closure(c.clone()),
            Kind::Native(n, bound) => Target::Native(n, bound.clone()),
            _ => Target::Other,
        },
        _ => Target::Other,
    };
    match target {
        Target::Closure(c) => {
            if super::runs(&c.func) {
                return super::invoke(it, &c, this, args);
            }
            let body = Body::of_func(&c.func);
            if let Some(params) = body.plain_params() {
                let scope = body.scope(it, &c.func, &c.env);
                if !params.is_empty() {
                    params.write(&mut scope.slots.borrow_mut(), args.iter_mut().map(take));
                }
                return it.run_body(&c, body, this, scope);
            }
            it.call(f, this, args.iter_mut().map(take).collect())
        }
        Target::Native(n, bound) => it.call_native(n, bound.unwrap_or(this), args),
        Target::Other => it.call(f, this, args.iter_mut().map(take).collect()),
    }
}

/// A binary operator: two numbers directly, two strings joined for `+`, anything else as `Interp::binary` does it.
#[inline]
fn binop(it: &Interp<'_>, k: &K, l: &V, r: &V) -> R<V> {
    let K::BinOp(code, text) = k else { unreachable!() };
    if let (V::Num(x), V::Num(y)) = (l, r) {
        if let Some(v) = num_binary(*code, *x, *y) {
            return Ok(v);
        }
    }
    if let (V::Str(x), V::Str(y)) = (l, r) {
        if *code == OpCode::Add {
            return join(it, x, y);
        }
    }
    it.binary(text, l.clone(), r.clone())
}

/// The iterators of the `for…of` loops a call is in, innermost last, each with how many values it gave.
pub(crate) type Live = Vec<(Iter, u64)>;

/// The same completion again: what an iterator is closed with, while the original goes on.
fn again(c: &Ctl) -> Ctl {
    match c {
        Ctl::Throw(v) => Ctl::Throw(v.clone()),
        Ctl::Ret(v) => Ctl::Ret(v.clone()),
        Ctl::Brk(l) => Ctl::Brk(l.clone()),
        Ctl::Cont(l) => Ctl::Cont(l.clone()),
        Ctl::Abandon => Ctl::Abandon,
    }
}

/// Closes the iterators left above `depth` (a loop that a `return` or an error left), innermost first, as a loop
/// leaving by that way closes its own. An error from `return()` replaces a normal ending, never an error.
#[cold]
#[inline(never)]
fn unwind(it: &Interp<'_>, live: &mut Live, depth: usize, mut flow: R<Exit>) -> R<Exit> {
    while live.len() > depth {
        let Some((iter, _)) = live.pop() else { break };
        let done = match &flow {
            Ok(_) => Ok(()),
            Err(c) => Err(again(c)),
        };
        if let (Err(e), true) = (it.iter_close(&iter, done), flow.is_ok()) {
            flow = Err(e);
        }
    }
    flow
}

pub(crate) fn run(it: &Interp<'_>, code: &Code, cx: &Cx, regs: *mut V, pend: *mut Pending) -> R<V> {
    let mut live = Live::new();
    let mut flow = match super::jit::call(it, code, cx, regs, pend, &mut live) {
        Some(flow) => flow,
        None => exec::<false>(it, code, cx, regs, pend, 0, &mut live),
    };
    if !live.is_empty() {
        flow = unwind(it, &mut live, 0, flow);
    }
    match flow {
        Ok(Exit::Ret(v)) => Ok(v),
        Ok(Exit::Done | Exit::Next(_)) => unreachable!("the end of a guarded part, outside one"),
        Err(e) => Err(e),
    }
}

/// Runs one instruction of `code` from `pc` (for the machine-code tier, which leaves to the machine what it does not
/// compile) and gives the place of the next one.
#[cfg_attr(not(feature = "jit"), allow(dead_code))]
pub(crate) fn step(
    it: &Interp<'_>,
    code: &Code,
    cx: &Cx,
    regs: *mut V,
    pend: *mut Pending,
    pc: usize,
    live: &mut Live,
) -> R<Exit> {
    exec::<true>(it, code, cx, regs, pend, pc, live)
}

/// The read or the write of a property at `pc` when the place it was found at before still holds it, answering
/// whether it was done; otherwise nothing is touched and the machine runs the instruction.
#[cfg_attr(not(feature = "jit"), allow(dead_code))]
pub(crate) fn quick(it: &Interp<'_>, code: &Code, regs: *mut V, pc: usize) -> bool {
    let _ = it;
    match code.ins[pc] {
        I::Get(d, o, x) => {
            let K::Key(kc) = &code.k[x as usize] else {
                unreachable!()
            };
            let cache = &kc.cache;
            // SAFETY: registers of the frame `code` runs on.
            let v = match unsafe { &*regs.add(o as usize) } {
                V::Obj(ob) => ob.cached_get(cache),
                _ => None,
            };
            match v {
                Some(v) => {
                    unsafe { *regs.add(d as usize) = v };
                    true
                }
                None => false,
            }
        }
        I::Set(o, x, s) => {
            let K::Key(kc) = &code.k[x as usize] else {
                unreachable!()
            };
            let name = &kc.name;
            // SAFETY: as above.
            let (target, value) = unsafe { (&*regs.add(o as usize), (*regs.add(s as usize)).clone()) };
            match target {
                V::Obj(ob) => ob.set_plain(name, value),
                _ => false,
            }
        }
        _ => false,
    }
}

/// Runs from instruction `start` to a `return`, or to the end of a guarded part of a `try`; with `ONE`, only the
/// instruction at `start`.
fn exec<const ONE: bool>(
    it: &Interp<'_>,
    code: &Code,
    cx: &Cx,
    regs: *mut V,
    pend: *mut Pending,
    start: usize,
    live: &mut Live,
) -> R<Exit> {
    let ins = &code.ins[..];
    let ks = &code.k[..];
    let mut pc = start;
    // SAFETY: beside the frame's registers; written by a `Lookup` before its `CallM` reads it.
    macro_rules! note {
        ($f:expr, $p:expr) => {
            unsafe { pend.add($f as usize).write($p) }
        };
    }
    // SAFETY (for the three below): the emitter numbers registers below `code.regs`, the size of this frame, which
    // stays where it is while the call runs; constants and jumps name places it made.
    macro_rules! r {
        ($x:expr) => {
            unsafe { &mut *regs.add($x as usize) }
        };
    }
    macro_rules! set {
        ($x:expr, $v:expr) => {{
            let v = $v;
            unsafe { *regs.add($x as usize) = v };
        }};
    }
    macro_rules! k {
        ($i:expr) => {
            unsafe { ks.get_unchecked($i as usize) }
        };
    }
    macro_rules! num_op {
        ($d:expr, $a:expr, $b:expr, $k:expr, $f:expr) => {{
            let v = match (&*r!($a), &*r!($b)) {
                (V::Num(x), V::Num(y)) => $f(*x, *y),
                (l, rr) => binop(it, k!($k), l, rr)?,
            };
            set!($d, v);
        }};
    }
    let mut stepped = false;
    loop {
        if ONE {
            if stepped {
                return Ok(Exit::Next(pc));
            }
            stepped = true;
        }
        let i = unsafe { *ins.get_unchecked(pc) };
        pc += 1;
        match i {
            I::Undef(d) => set!(d, V::Undef),
            I::Val(d, x) => {
                let K::Val(v) = k!(x) else { unreachable!() };
                set!(d, v.clone());
            }
            I::Move(d, s) => {
                let v = r!(s).clone();
                set!(d, v);
            }
            I::This(d) => set!(d, cx.this.clone()),
            I::Var(d, x) => {
                let K::Var(e, n, res) = k!(x) else { unreachable!() };
                let v = match cx.scope.get_resolved(res, n) {
                    Some(v) => v,
                    None => it.eval_full(e, cx)?,
                };
                set!(d, v);
            }
            I::SetVar(x, s) => {
                let K::Var(e, n, res) = k!(x) else { unreachable!() };
                let v = r!(s).clone();
                if !cx.scope.set_resolved(res, n, v.clone()) {
                    it.assign_to(e, v, cx)?;
                }
            }
            I::Decl(x, s) => {
                let K::Decl(pat) = k!(x) else { unreachable!() };
                let v = r!(s).clone();
                match pat {
                    Pat::Id { r: res, .. } => match res.get() {
                        Some(rr) if rr.hops == 0 && Rc::ptr_eq(&cx.scope.layout, &rr.layout) => {
                            cx.scope.slots.borrow_mut()[rr.slot as usize] = Some(v);
                        }
                        _ => it.bind(pat, v, cx, true)?,
                    },
                    _ => it.bind(pat, v, cx, true)?,
                }
            }
            I::AssignTo(x, s) => {
                let K::Node(t) = k!(x) else { unreachable!() };
                it.assign_to(t, r!(s).clone(), cx)?;
            }
            I::Ref(d, x) => {
                let K::Ref(g, id) = k!(x) else { unreachable!() };
                let found = match g.get() {
                    Some(&i) => it.globals.borrow()[i].clone(),
                    None => None,
                };
                let v = match found {
                    Some(v) => v,
                    None => it.global(id)?,
                };
                set!(d, v);
            }
            I::Global(d, x) => {
                let K::Name(n) = k!(x) else { unreachable!() };
                set!(d, it.global_value(n));
            }
            I::Host(d, x) => {
                let K::Name(n) = k!(x) else { unreachable!() };
                set!(d, it.host_value(n));
            }
            I::React(d, x) => {
                let K::Name(n) = k!(x) else { unreachable!() };
                set!(d, it.react_value(n));
            }
            I::Get(d, o, x) => {
                let K::Key(kc) = k!(x) else { unreachable!() };
                let (name, cache) = (&kc.name, &kc.cache);
                let b = &*r!(o);
                let v = match b {
                    V::Obj(ob) => match ob.cached_get(cache) {
                        Some(v) => v,
                        None => match cache.get_and_fill(ob, name) {
                            Some(v) => v,
                            None => it.get(b, &V::Str(name.clone()))?,
                        },
                    },
                    _ => it.get(b, &V::Str(name.clone()))?,
                };
                set!(d, v);
            }
            I::GetIdx(d, o, kr) => {
                let (b, key) = (&*r!(o), &*r!(kr));
                let v = match (b, key) {
                    (V::Obj(ob), V::Str(s)) => match ob.plain_get(s) {
                        Some(v) => v,
                        None => it.get(b, key)?,
                    },
                    _ => it.get(b, key)?,
                };
                set!(d, v);
            }
            I::Set(o, x, s) => {
                let K::Key(kc) = k!(x) else { unreachable!() };
                let name = &kc.name;
                it.set_rc(r!(o), name, r!(s).clone())?;
            }
            I::SetIdx(o, kr, s) => {
                let key = it.key(r!(kr))?;
                it.set_rc(r!(o), &key, r!(s).clone())?;
            }
            I::Call { dst, f, args, n } => {
                // SAFETY: the arguments are registers of this frame, apart from `f`.
                let list = unsafe { std::slice::from_raw_parts_mut(regs.add(args as usize), n as usize) };
                let v = call(it, r!(f), V::Undef, list)?;
                set!(dst, v);
            }
            I::Lookup { f, obj, site, exit } => {
                let K::Method(m) = k!(site) else { unreachable!() };
                let b = &*r!(obj);
                if let Some((group, name)) = m.site.get(it, b).or_else(|| m.statics.get(b, &m.key)) {
                    note!(f, Pending::Known(group, name));
                    continue;
                }
                match it.method_cached(b, &m.key, &m.cache)? {
                    Callee::Value(v) => {
                        if exit != NONE && v.is_nullish() {
                            pc = exit as usize;
                            continue;
                        }
                        m.statics.fill(b, &m.key, &v);
                        if !matches!(v, V::Obj(_)) {
                            return it.not_a_method(m.obj, b, &m.key, &v);
                        }
                        set!(f, v);
                        note!(f, Pending::Value);
                    }
                    Callee::Native(name) => {
                        m.site.fill(b, name);
                        note!(f, Pending::Native(name));
                    }
                }
            }
            I::LookupIdx {
                f,
                obj,
                key,
                exit,
                node,
            } => {
                let K::Node(o) = k!(node) else { unreachable!() };
                let b = &*r!(obj);
                let key = it.key(r!(key))?;
                match it.method(b, &key)? {
                    Callee::Value(v) => {
                        if exit != NONE && v.is_nullish() {
                            pc = exit as usize;
                            continue;
                        }
                        if !matches!(v, V::Obj(_)) {
                            return it.not_a_method(o, b, &key, &v);
                        }
                        set!(f, v);
                        note!(f, Pending::Value);
                    }
                    Callee::Native(name) => note!(f, Pending::Native(name)),
                }
            }
            I::CallM { dst, f, obj, args, n } => {
                let this = r!(obj).clone();
                // SAFETY: as for `Call`.
                let list = unsafe { std::slice::from_raw_parts_mut(regs.add(args as usize), n as usize) };
                // SAFETY: the `Lookup` into `f` wrote it.
                let v = match unsafe { pend.add(f as usize).read() } {
                    Pending::Known(group, name) => it.call_native_in(group, name, this, list)?,
                    Pending::Native(name) => it.call_native(name, this, list)?,
                    Pending::Value => call(it, r!(f), this, list)?,
                };
                set!(dst, v);
            }
            I::CallA {
                dst,
                f,
                obj,
                list,
                method,
            } => {
                let mut items = items_of(r!(list));
                let v = if method {
                    let this = r!(obj).clone();
                    // SAFETY: the `Lookup` into `f` wrote it.
                    match unsafe { pend.add(f as usize).read() } {
                        Pending::Known(group, name) => it.call_native_in(group, name, this, &items)?,
                        Pending::Native(name) => it.call_native(name, this, &items)?,
                        Pending::Value => call(it, r!(f), this, &mut items)?,
                    }
                } else {
                    call(it, r!(f), V::Undef, &mut items)?
                };
                set!(dst, v);
            }
            I::NewA { dst, f, list } => {
                let items = items_of(r!(list));
                let v = it.construct(r!(f), items)?;
                set!(dst, v);
            }
            I::ElInit(p, k) => {
                set!(p, V::Obj(O::new(Kind::Plain, None)));
                set!(k, V::Null);
            }
            I::ElProp(p, key, x, v) => {
                let K::Key(kc) = k!(x) else { unreachable!() };
                let name = &kc.name;
                let value = take(r!(v));
                let V::Obj(props) = r!(p).clone() else { unreachable!() };
                // SAFETY: `key` is a register of this frame, apart from the ones the call reads.
                it.element_prop(&props, unsafe { &mut *regs.add(key as usize) }, name, value)?;
            }
            I::ElPropIdx(p, key, name, v) => {
                let name = it.key(r!(name))?;
                let value = take(r!(v));
                let V::Obj(props) = r!(p).clone() else { unreachable!() };
                // SAFETY: as for `ElProp`.
                it.element_prop(&props, unsafe { &mut *regs.add(key as usize) }, &name, value)?;
            }
            I::ElSpread(p, key, v) => {
                let V::Obj(props) = r!(p).clone() else { unreachable!() };
                let src = r!(v).clone();
                // SAFETY: as for `ElProp`.
                it.element_spread(&props, unsafe { &mut *regs.add(key as usize) }, &src)?;
            }
            I::ElMake {
                dst,
                ty,
                props,
                args,
                n,
                list,
            } => {
                let kids: Vec<V> = if list {
                    items_of(r!(args))
                } else {
                    (0..n).map(|i| take(r!(args + i))).collect()
                };
                let V::Obj(p) = r!(props).clone() else { unreachable!() };
                let key = r!(props + 1).clone();
                let v = it.element_made(r!(ty).clone(), p, key, kids)?;
                set!(dst, v);
            }
            I::ToKey(r) => {
                let key = it.key(r!(r))?;
                set!(r, V::Str(key));
            }
            I::PutIdx(o, k, s) => {
                let key = it.key(r!(k))?;
                let v = take(r!(s));
                if let V::Obj(ob) = &*r!(o) {
                    ob.set_own_rc(&key, v);
                }
            }
            I::Accessor(o, k, f, getter) => {
                let key = it.key(r!(k))?;
                let f = r!(f).clone();
                if let V::Obj(ob) = &*r!(o) {
                    // `get x()` and `set x(v)` of one literal make one property with both.
                    let (mut get, mut set) = match ob.0.borrow().props.get(&key) {
                        Some(Slot::Accessor(g, s)) => (g.clone(), s.clone()),
                        _ => (None, None),
                    };
                    if getter {
                        get = Some(f);
                    } else {
                        set = Some(f);
                    }
                    ob.0.borrow_mut().props.insert(key, Slot::Accessor(get, set));
                }
            }
            I::NewArr(d) => set!(d, V::Obj(O::new(Kind::Array(Vec::new()), None))),
            I::Push(a, s) => {
                let v = take(r!(s));
                if let V::Obj(o) = &*r!(a) {
                    if let Kind::Array(items) = &mut o.0.borrow_mut().kind {
                        items.push(v);
                    }
                }
            }
            I::SpreadArr(a, s) => {
                let more = it.iterate(r!(s))?;
                if let V::Obj(o) = &*r!(a) {
                    if let Kind::Array(items) = &mut o.0.borrow_mut().kind {
                        items.extend(more);
                    }
                }
            }
            I::Delete(d, o, k) => {
                let key = it.key(r!(k))?;
                let v = it.delete_value(r!(o), &key)?;
                set!(d, v);
            }
            I::New { dst, f, args, n } => {
                let list: Vec<V> = (0..n).map(|i| take(r!(args + i))).collect();
                let v = it.construct(r!(f), list)?;
                set!(dst, v);
            }
            I::CheckFn(fr, x) => {
                if !matches!(r!(fr), V::Obj(_)) {
                    let K::Node(f) = k!(x) else { unreachable!() };
                    return it.not_callable(f, r!(fr), "function");
                }
            }
            I::CheckCtor(fr, x) => {
                if !matches!(r!(fr), V::Obj(_)) {
                    let K::Node(f) = k!(x) else { unreachable!() };
                    return it.not_callable(f, r!(fr), "constructor");
                }
            }
            I::Bin(d, a, b, x) => {
                let v = binop(it, k!(x), r!(a), r!(b))?;
                set!(d, v);
            }
            I::Add(d, a, b, x) => num_op!(d, a, b, x, |x: f64, y: f64| V::Num(x + y)),
            I::Sub(d, a, b, x) => num_op!(d, a, b, x, |x: f64, y: f64| V::Num(x - y)),
            I::Lt(d, a, b, x) => num_op!(d, a, b, x, |x: f64, y: f64| V::Bool(x < y)),
            I::Gt(d, a, b, x) => num_op!(d, a, b, x, |x: f64, y: f64| V::Bool(x > y)),
            I::Le(d, a, b, x) => num_op!(d, a, b, x, |x: f64, y: f64| V::Bool(x <= y)),
            I::Ge(d, a, b, x) => num_op!(d, a, b, x, |x: f64, y: f64| V::Bool(x >= y)),
            I::StrictEq(d, a, b) => {
                let v = strict_eq(r!(a), r!(b));
                set!(d, V::Bool(v));
            }
            I::StrictNe(d, a, b) => {
                let v = !strict_eq(r!(a), r!(b));
                set!(d, V::Bool(v));
            }
            I::Not(d, a) => {
                let v = !r!(a).truthy();
                set!(d, V::Bool(v));
            }
            I::Neg(d, a) => {
                let v = match &*r!(a) {
                    V::Num(n) => V::Num(-n),
                    v => it.negate(v)?,
                };
                set!(d, v);
            }
            I::Plus(d, a) => {
                let v = match &*r!(a) {
                    V::Num(n) => *n,
                    v => it.to_num(v)?,
                };
                set!(d, V::Num(v));
            }
            I::BitNot(d, a) => {
                let v = &it.to_primitive_number(&*r!(a))?;
                let v = match it.bigint_not(v) {
                    Some(b) => b,
                    None => V::Num(!(to_i32(it.to_num(v)?)) as f64),
                };
                set!(d, v);
            }
            I::TypeOf(d, a) => {
                let v = type_name(r!(a).type_of());
                set!(d, V::Str(v));
            }
            I::TypeOfVar(d, x) => {
                let K::TypeName(n, cell) = k!(x) else { unreachable!() };
                let v = cell
                    .get()
                    .map_or_else(|| cx.scope.lookup(n), |r| cx.scope.get_resolved(r, n));
                let t = match v {
                    Some(v) => v.type_of(),
                    None if cx.scope.uninitialised(n) => return Err(it.name_error(&cx.scope, n)),
                    None => "undefined",
                };
                set!(d, V::Str(type_name(t)));
            }
            I::Step(d, t, inc, prefix) => {
                let (old, new) = match &*r!(t) {
                    V::Num(x) => (V::Num(*x), V::Num(if inc { *x + 1.0 } else { *x - 1.0 })),
                    v => it.step(v, inc)?,
                };
                let out = if prefix { new.clone() } else { old };
                set!(t, new);
                set!(d, out);
            }
            I::StepVar(d, x, inc, prefix, node) => {
                let K::Var(_, n, res) = k!(x) else { unreachable!() };
                if let Some(t) = cx.scope.target(res) {
                    let mut slots = t.slots.borrow_mut();
                    if let Some(V::Num(x)) = &mut slots[res.slot as usize] {
                        let old = *x;
                        *x = if inc { old + 1.0 } else { old - 1.0 };
                        let v = if prefix { *x } else { old };
                        drop(slots);
                        set!(d, V::Num(v));
                        continue;
                    }
                }
                if let Some(V::Num(old)) = cx.scope.get_resolved(res, n) {
                    let new = if inc { old + 1.0 } else { old - 1.0 };
                    if cx.scope.set_resolved(res, n, V::Num(new)) {
                        set!(d, V::Num(if prefix { new } else { old }));
                        continue;
                    }
                }
                let K::Node(e) = k!(node) else { unreachable!() };
                let v = it.eval_full(e, cx)?;
                set!(d, v);
            }
            I::Jmp(l) => pc = l as usize,
            I::Back(l, id) => {
                let n = super::jit::back(it, code, cx, regs, pend, live, id, l);
                if n == super::jit::FINISH {
                    return super::jit::finish();
                }
                pc = n as usize;
            }
            I::BackT(c, l, id) => {
                if r!(c).truthy() {
                    let n = super::jit::back(it, code, cx, regs, pend, live, id, l);
                    if n == super::jit::FINISH {
                        return super::jit::finish();
                    }
                    pc = n as usize;
                }
            }
            I::JmpT(c, l) => {
                if r!(c).truthy() {
                    pc = l as usize;
                }
            }
            I::JmpF(c, l) => {
                if !r!(c).truthy() {
                    pc = l as usize;
                }
            }
            I::JmpNullish(c, l) => {
                if r!(c).is_nullish() {
                    pc = l as usize;
                }
            }
            I::JmpNotNullish(c, l) => {
                if !r!(c).is_nullish() {
                    pc = l as usize;
                }
            }
            I::JmpDef(c, l) => {
                if !matches!(r!(c), V::Undef) {
                    pc = l as usize;
                }
            }
            I::Closure(d, x) => {
                let K::Func(f) = k!(x) else { unreachable!() };
                set!(d, it.closure(f, cx));
            }
            I::Arr(d, s, n) => {
                let items: Vec<V> = (0..n).map(|i| take(r!(s + i))).collect();
                set!(d, V::Obj(O::new(Kind::Array(items), None)));
            }
            I::Obj(d, x, s, n) => {
                let K::Shape(ks) = k!(x) else { unreachable!() };
                let (keys, shape) = (&ks.0, &ks.1);
                let slots: Vec<Slot> = (0..n).map(|i| Slot::Data(take(r!(s + i)))).collect();
                let props = match shape.get_or_init(|| crate::logic::props::shape_of(keys)) {
                    Some(sh) => Props::with_shape(sh.clone(), slots),
                    None => {
                        let mut props = Props::default();
                        for (key, v) in keys.iter().zip(slots) {
                            props.push_new(key.clone(), v);
                        }
                        props
                    }
                };
                set!(d, V::Obj(O::with_props(props)));
            }
            I::NewObj(d) => set!(d, V::Obj(O::new(Kind::Plain, None))),
            I::Put(o, x, s) => {
                let K::Key(kc) = k!(x) else { unreachable!() };
                let name = &kc.name;
                let v = take(r!(s));
                if let V::Obj(ob) = &*r!(o) {
                    ob.0.borrow_mut().props.insert(name.clone(), Slot::Data(v));
                }
            }
            I::Spread(o, s, after) => {
                if let V::Obj(ob) = &*r!(o) {
                    it.copy_props_room(r!(s), ob, after as usize)?;
                }
            }
            I::Tpl(d, x, s) => {
                let K::Tpl(parts, text) = k!(x) else { unreachable!() };
                let v = template(it, parts, *text, regs, s as usize)?;
                set!(d, v);
            }
            I::ForInInit(b, src) => {
                let target = take(r!(src));
                let keys: Vec<V> = it.for_in_keys(&target)?.into_iter().map(V::Str).collect();
                set!(b, target);
                set!(b + 1, V::Obj(O::new(Kind::Array(keys), None)));
                set!(b + 2, V::Num(0.0));
            }
            I::ForInNext(d, b, exit) => {
                let V::Num(at) = *r!(b + 2) else { unreachable!() };
                let mut at = at as usize;
                let found = {
                    let V::Obj(keys) = &*r!(b + 1) else { unreachable!() };
                    let keys = keys.0.borrow();
                    let Kind::Array(list) = &keys.kind else { unreachable!() };
                    loop {
                        match list.get(at) {
                            None => break None,
                            Some(V::Str(k)) => {
                                at += 1;
                                if it.for_in_has(&*r!(b), k) {
                                    break Some(k.clone());
                                }
                            }
                            Some(_) => unreachable!(),
                        }
                    }
                };
                set!(b + 2, V::Num(at as f64));
                match found {
                    Some(k) => set!(d, V::Str(k)),
                    None => {
                        set!(b + 1, V::Undef);
                        pc = exit as usize;
                    }
                }
            }
            I::ForOfInit(src) => {
                let v = take(r!(src));
                live.push((it.get_iter(&v)?, 0));
            }
            I::ForOfNext(d, exit) => {
                let Some((iter, n)) = live.last_mut() else {
                    unreachable!()
                };
                *n += 1;
                if *n > 50_000_000 && !matches!(iter, Iter::Array(..)) {
                    live.pop();
                    return it.unsupported("a loop ran more than 50 million times");
                }
                match it.iter_step(iter) {
                    Ok(Some(v)) => set!(d, v),
                    Ok(None) => {
                        live.pop();
                        pc = exit as usize;
                    }
                    Err(e) => {
                        live.pop();
                        return Err(e);
                    }
                }
            }
            I::ForOfEnd => {
                let Some((iter, _)) = live.pop() else { unreachable!() };
                it.iter_close(&iter, Ok(()))?;
            }
            I::Try(x) => {
                let K::Try(g) = k!(x) else { unreachable!() };
                let depth = live.len();
                let mut flow = exec::<false>(it, code, cx, regs, pend, pc, live);
                if live.len() > depth {
                    flow = unwind(it, live, depth, flow);
                }
                if let (Err(Ctl::Throw(err)), Some((at, into))) = (&flow, g.catch) {
                    // Code the translation cannot run is never swallowed by the app's own `catch`.
                    if !it.is_unsupported(err) {
                        let err = err.clone();
                        if let Some(reg) = into {
                            set!(reg, err);
                        }
                        flow = exec::<false>(it, code, cx, regs, pend, at as usize, live);
                        if live.len() > depth {
                            flow = unwind(it, live, depth, flow);
                        }
                    }
                }
                if let (Some(at), false) = (g.fin, matches!(flow, Err(Ctl::Abandon))) {
                    match exec::<false>(it, code, cx, regs, pend, at as usize, live) {
                        Ok(Exit::Done) => {}
                        other => flow = unwind(it, live, depth, other),
                    }
                }
                match flow {
                    Ok(Exit::Done) => pc = g.after as usize,
                    other => return other,
                }
            }
            I::TryEnd | I::CatchEnd | I::FinallyEnd => return Ok(Exit::Done),
            I::Ex(d, x) => {
                let K::Ex(f) = k!(x) else { unreachable!() };
                let v = f(it, cx)?;
                set!(d, v);
            }
            I::St(x) => {
                let K::St(f) = k!(x) else { unreachable!() };
                match f(it, cx) {
                    Ok(()) => {}
                    Err(Ctl::Ret(v)) => return Ok(Exit::Ret(v)),
                    Err(e) => return Err(e),
                }
            }
            I::Bind(x, s) => {
                let K::Bind(b) = k!(x) else { unreachable!() };
                b(it, cx, r!(s).clone())?;
            }
            I::BindRegs(x, s) => {
                let K::Pat(pat) = k!(x) else { unreachable!() };
                let v = take(r!(s));
                bind_regs(it, cx, regs, pat, v)?;
            }
            I::Ret(s) => return Ok(Exit::Ret(take(r!(s)))),
            I::RetUndef => return Ok(Exit::Ret(V::Undef)),
            I::Throw(s) => return Err(Ctl::Throw(take(r!(s)))),
            I::Tdz(x) => {
                let K::Name(n) = k!(x) else { unreachable!() };
                let message = format!("Cannot access '{n}' before initialization");
                return Err(Ctl::Throw(it.error("ReferenceError", &message)));
            }
        }
    }
}

/// Binds `v` to a pattern (`plan::simple`) whose names are registers of the frame, as the compiled closure binds it;
/// in an assignment, a name that is not one is a variable of a scope around the function, assigned there.
fn bind_regs(it: &Interp<'_>, cx: &Cx, regs: *mut V, pat: &Pat, v: V) -> R<()> {
    match pat {
        Pat::Id { n, r } => {
            match r.get().and_then(Resolved::reg) {
                // SAFETY: a register of this frame.
                Some(reg) => unsafe { *regs.add(reg as usize) = v },
                None => {
                    let done = match r.get() {
                        Some(r) => cx.scope.set_resolved(r, n, v),
                        None => cx.scope.assign(n, v),
                    };
                    if !done {
                        return Err(it.name_error(&cx.scope, n));
                    }
                }
            }
            Ok(())
        }
        Pat::Obj { props, .. } => {
            if v.is_nullish() {
                return it.type_error("Cannot destructure undefined or null");
            }
            for p in props.iter() {
                let found = match &v {
                    V::Obj(o) => o.plain_get(&p.key),
                    _ => None,
                };
                let item = match found {
                    Some(x) => x,
                    None => it.get_str(&v, &p.key)?,
                };
                bind_regs(it, cx, regs, &p.pat, item)?;
            }
            Ok(())
        }
        Pat::Arr { items, .. } => {
            // A short array, as `[key, value]` of `Object.entries`, is read in place.
            let direct = match &v {
                V::Obj(o) => o.0.borrow().plain_items().map(|list| {
                    (0..items.len())
                        .map(|i| list.get(i).cloned().unwrap_or(V::Undef))
                        .collect::<smallvec::SmallVec<[V; 4]>>()
                }),
                _ => None,
            };
            if let Some(values) = direct {
                for (item, x) in items.iter().zip(values) {
                    if let Some(item) = item {
                        bind_regs(it, cx, regs, &item.pat, x)?;
                    }
                }
                return Ok(());
            }
            it.destructure(
                &v,
                items.len(),
                false,
                |i, fetch| {
                    let x = fetch()?;
                    match &items[i] {
                        Some(item) => bind_regs(it, cx, regs, &item.pat, x),
                        None => Ok(()),
                    }
                },
                |_| Ok(()),
            )
        }
        Pat::Target { .. } => unreachable!("a pattern the plan keeps"),
    }
}

/// A template literal's string, as the compiled closure makes it: its values from `at` on, in order.
fn template(it: &Interp<'_>, parts: &[Option<&'static str>], text: usize, regs: *mut V, at: usize) -> R<V> {
    let mut out = String::with_capacity(text);
    let mut next = at;
    for (i, p) in parts.iter().enumerate() {
        match p {
            Some(t) => out.push_str(t),
            None => {
                // SAFETY: the template's values are registers of the frame, from `at` on.
                let v = unsafe { &*regs.add(next) };
                next += 1;
                match v {
                    V::Str(s) => out.push_str(s),
                    V::Num(n) => push_num(&mut out, *n),
                    v => match wtf_of(v) {
                        Some(w) => return template_units(it, &out, &w, &parts[i + 1..], regs, next),
                        None => out.push_str(&it.to_str(v)?),
                    },
                }
                it.string_size(out.len())?;
            }
        }
    }
    it.string_size(out.len())?;
    Ok(V::Str(Str::from(out)))
}

/// The rest of a template literal once a value is a string with a lone surrogate in it: joined by code units.
#[cold]
#[inline(never)]
fn template_units(
    it: &Interp<'_>,
    done: &str,
    wtf: &[u16],
    rest: &[Option<&'static str>],
    regs: *mut V,
    mut next: usize,
) -> R<V> {
    let mut u: Vec<u16> = done.encode_utf16().collect();
    u.extend_from_slice(wtf);
    for p in rest {
        match p {
            Some(t) => u.extend(t.encode_utf16()),
            None => {
                // SAFETY: as in `template`.
                let v = unsafe { &*regs.add(next) };
                next += 1;
                match wtf_of(v) {
                    Some(w) => u.extend_from_slice(&w),
                    None => u.extend(it.to_str(v)?.encode_utf16()),
                }
            }
        }
        it.string_size(u.len() * 2)?;
    }
    Ok(V::from_units(&u))
}
