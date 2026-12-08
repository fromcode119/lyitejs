//! The `Iterator` global: `Iterator.from` and the helpers on `Iterator.prototype` (`map`, `filter`, `take`, …).
//! A helper that returns an iterator is a generator whose body is written here, in Rust; one that consumes the
//! iterator (`toArray`, `reduce`, `some`, …) reads it to the end, or as far as it needs, and closes it if it stops
//! early.

use super::generator::Iter;
use super::interp::{Ctl, Interp, R};
use super::value::{O, V};

/// The helpers on `Iterator.prototype`: key, built-in name and `length`.
pub const HELPERS: [(&str, &str, u32); 11] = [
    ("map", "iter.map", 1),
    ("filter", "iter.filter", 1),
    ("take", "iter.take", 1),
    ("drop", "iter.drop", 1),
    ("flatMap", "iter.flatMap", 1),
    ("reduce", "iter.reduce", 1),
    ("toArray", "iter.toArray", 0),
    ("forEach", "iter.forEach", 1),
    ("some", "iter.some", 1),
    ("every", "iter.every", 1),
    ("find", "iter.find", 1),
];

/// An iterator read directly through the `next` it had when the helper began (`GetIteratorDirect`).
#[derive(Clone)]
struct Direct {
    it: V,
    next: V,
}

impl Interp<'_> {
    fn direct(&self, o: &V) -> R<Direct> {
        Ok(Direct {
            it: o.clone(),
            next: self.get_str(o, "next")?,
        })
    }

    fn step_direct(&self, d: &Direct) -> R<Option<V>> {
        let mut i = Iter::Obj {
            it: d.it.clone(),
            next: d.next.clone(),
            sync: false,
        };
        self.iter_step(&mut i)
    }

    /// `IteratorClose(d, completion)` for a completion carrying a value.
    fn close_direct<T>(&self, it: &V, completion: R<T>) -> R<T> {
        let i = Iter::Obj {
            it: it.clone(),
            next: V::Undef,
            sync: false,
        };
        match completion {
            Ok(v) => self.iter_close(&i, Ok(())).map(|()| v),
            Err(e) => match self.iter_close(&i, Err(e)) {
                Err(e) => Err(e),
                Ok(()) => unreachable!("closing keeps an abrupt completion"),
            },
        }
    }

    /// `IfAbruptCloseIterator`: a failure closes the iterator and is passed on; a value is passed on as it is.
    fn close_if_abrupt<T>(&self, it: &V, completion: R<T>) -> R<T> {
        match completion {
            Ok(v) => Ok(v),
            e => self.close_direct(it, e),
        }
    }

    /// A callable argument, or the `TypeError` a helper throws after closing the iterator it was called on.
    fn callable_or_close(&self, o: &V, f: &V) -> R<()> {
        if f.obj().is_some_and(|f| f.is_callable()) {
            return Ok(());
        }
        let e = self.type_error::<()>(format!("{} is not a function", self.describe(f)));
        self.close_direct(o, e)
    }

    /// `take` and `drop`'s argument: a whole number, at least zero; `Infinity` allowed.
    fn limit_or_close(&self, o: &V, limit: &V) -> R<f64> {
        let n = match self.to_num(limit) {
            Ok(n) => n,
            Err(e) => return self.close_direct(o, Err(e)),
        };
        if n.is_nan() || (n.is_finite() && n > 9007199254740991.0) {
            let e = Err(Ctl::Throw(
                self.error("RangeError", &format!("{} must be positive", self.describe(limit))),
            ));
            return self.close_direct(o, e);
        }
        let n = n.trunc();
        if n < 0.0 {
            let e = Err(Ctl::Throw(
                self.error("RangeError", &format!("{} must be positive", self.describe(limit))),
            ));
            return self.close_direct(o, e);
        }
        Ok(n)
    }

    /// `this` of a helper, which must be an object.
    fn helper_this(&self, this: &V, name: &str) -> R<V> {
        if !matches!(this, V::Obj(_)) {
            return self.type_error(format!("Iterator.prototype.{name} called on {}", self.describe(this)));
        }
        Ok(this.clone())
    }

    /// `GetIteratorFlattenable`: an iterator, or an iterable's iterator; a string only when `strings`.
    fn flattenable(&self, v: &V, strings: bool) -> R<Direct> {
        let acceptable = matches!(v, V::Obj(_)) || (strings && matches!(v, V::Str(_)));
        if !acceptable {
            return self.type_error(format!("{} is not an object", self.describe(v)));
        }
        let m = self.get_str(v, "@@Symbol.iterator")?;
        let it = if m.is_nullish() && self.builtin_list(v).is_none() {
            v.clone()
        } else {
            self.get_iterator_object(v)?
        };
        if !matches!(it, V::Obj(_)) {
            return self.type_error(format!("{} is not an object", self.describe(&it)));
        }
        self.direct(&it)
    }

    /// Whether `o` inherits from `Iterator.prototype`.
    fn is_iterator_instance(&self, o: &V) -> bool {
        let proto = self.iterator_prototype();
        let mut cur = o.obj().and_then(|o| o.0.borrow().proto.clone());
        while let Some(c) = cur {
            if c.ptr_eq(&proto) {
                return true;
            }
            cur = c.0.borrow().proto.clone();
        }
        false
    }

    /// A setter of `Iterator.prototype` that defines the property on the object it is called on, never on the
    /// prototype itself (`SetterThatIgnoresPrototypeProperties`).
    fn set_ignoring_prototype(&self, this: &V, key: &str, v: V) -> R<V> {
        let Some(o) = this.obj() else {
            return self.type_error(format!("Cannot set {key} on {}", self.describe(this)));
        };
        if o.ptr_eq(&self.iterator_prototype()) {
            return self.type_error(format!("Cannot set {key} on Iterator.prototype"));
        }
        if o.own(key).is_none() {
            o.set_own(key, v);
        } else {
            self.set(this, key, v)?;
        }
        Ok(V::Undef)
    }

    pub(crate) fn iterator_native(&self, name: &str, this: &V, args: &[V]) -> R<V> {
        let a = |i: usize| args.get(i).cloned().unwrap_or(V::Undef);
        match name {
            "iter.self" => Ok(this.clone()),
            "iter.tag-get" => Ok(V::str("Iterator")),
            "iter.tag-set" => self.set_ignoring_prototype(this, "@@Symbol.toStringTag", a(0)),
            "iter.ctor-get" => Ok(self.native("Iterator")),
            "iter.ctor-set" => self.set_ignoring_prototype(this, "constructor", a(0)),
            "Iterator" => self.type_error("Constructor Iterator requires 'new'"),
            "Iterator.from" => {
                let d = self.flattenable(&a(0), true)?;
                if self.is_iterator_instance(&d.it) {
                    return Ok(d.it);
                }
                Ok(self.wrap_for_valid_iterator(d))
            }
            "Iterator.concat" => {
                let mut sources = Vec::with_capacity(args.len());
                for item in args {
                    if !matches!(item, V::Obj(_)) {
                        return self.type_error(format!("{} is not an object", self.describe(item)));
                    }
                    let m = self.get_str(item, "@@Symbol.iterator")?;
                    if m.is_nullish() && self.builtin_list(item).is_none() {
                        return self.type_error(format!("{} is not iterable", self.describe(item)));
                    }
                    sources.push((item.clone(), m));
                }
                let roots = sources.iter().flat_map(|(item, m)| [item.clone(), m.clone()]).collect();
                self.helper_object(V::Undef, roots, move |it| {
                    for (item, m) in sources {
                        let inner = if m.is_nullish() {
                            it.get_iterator_object(&item)?
                        } else {
                            it.call_iterator_method(&m, &item)?
                        };
                        if !matches!(inner, V::Obj(_)) {
                            return it.type_error("Result of the Symbol.iterator method is not an object");
                        }
                        let d = it.direct(&inner)?;
                        let _held = it.held.hold_all([d.it.clone(), d.next.clone()].into_iter());
                        while let Some(v) = it.step_direct(&d)? {
                            let y = it.gen_yield(v);
                            it.close_if_abrupt(&d.it, y)?;
                        }
                    }
                    Ok(V::Undef)
                })
            }
            "wrap.next" | "wrap.return" => {
                let Some((it, next)) = self.wrapped(this) else {
                    return self.type_error(format!("{name} called on an incompatible receiver"));
                };
                if name == "wrap.next" {
                    return self.call(&next, it, vec![]);
                }
                let m = self.get_str(&it, "return")?;
                if m.is_nullish() {
                    return Ok(self.iter_result(V::Undef, true));
                }
                self.call(&m, it, vec![])
            }
            "iter.map" | "iter.filter" | "iter.flatMap" => {
                let o = self.helper_this(this, &name[5..])?;
                let f = a(0);
                self.callable_or_close(&o, &f)?;
                let d = self.direct(&o)?;
                let kind = name.to_string();
                let roots = vec![f.clone(), d.next.clone()];
                self.helper_object(o, roots, move |it| {
                    let mut counter = 0.0;
                    loop {
                        let Some(value) = it.step_direct(&d)? else {
                            return Ok(V::Undef);
                        };
                        let r = it.call(&f, V::Undef, vec![value.clone(), V::Num(counter)]);
                        let r = it.close_if_abrupt(&d.it, r)?;
                        counter += 1.0;
                        match kind.as_str() {
                            "iter.map" => {
                                let y = it.gen_yield(r);
                                it.close_if_abrupt(&d.it, y)?;
                            }
                            "iter.filter" => {
                                if r.truthy() {
                                    let y = it.gen_yield(value);
                                    it.close_if_abrupt(&d.it, y)?;
                                }
                            }
                            _ => {
                                let inner = it.flattenable(&r, false);
                                let inner = it.close_if_abrupt(&d.it, inner)?;
                                let _held = it.held.hold_all([inner.it.clone(), inner.next.clone()].into_iter());
                                loop {
                                    let v = it.step_direct(&inner);
                                    let Some(v) = it.close_if_abrupt(&d.it, v)? else { break };
                                    if let Err(e) = it.gen_yield(v) {
                                        let back = it.close_direct::<()>(&inner.it, Err(e));
                                        return it.close_direct(&d.it, back.map(|()| V::Undef));
                                    }
                                }
                            }
                        }
                    }
                })
            }
            "iter.take" | "iter.drop" => {
                let o = self.helper_this(this, &name[5..])?;
                let limit = self.limit_or_close(&o, &a(0))?;
                let d = self.direct(&o)?;
                let take = name == "iter.take";
                let roots = vec![d.next.clone()];
                self.helper_object(o, roots, move |it| {
                    let mut remaining = limit;
                    if take {
                        loop {
                            if remaining == 0.0 {
                                return it.close_direct(&d.it, Err(Ctl::Ret(V::Undef)));
                            }
                            if remaining.is_finite() {
                                remaining -= 1.0;
                            }
                            let Some(v) = it.step_direct(&d)? else {
                                return Ok(V::Undef);
                            };
                            let y = it.gen_yield(v);
                            it.close_if_abrupt(&d.it, y)?;
                        }
                    }
                    while remaining > 0.0 {
                        if remaining.is_finite() {
                            remaining -= 1.0;
                        }
                        if it.step_direct(&d)?.is_none() {
                            return Ok(V::Undef);
                        }
                    }
                    loop {
                        let Some(v) = it.step_direct(&d)? else {
                            return Ok(V::Undef);
                        };
                        let y = it.gen_yield(v);
                        it.close_if_abrupt(&d.it, y)?;
                    }
                })
            }
            "iter.reduce" => {
                let o = self.helper_this(this, "reduce")?;
                let f = a(0);
                self.callable_or_close(&o, &f)?;
                let d = self.direct(&o)?;
                let (mut acc, mut counter) = if args.len() < 2 {
                    match self.step_direct(&d)? {
                        Some(v) => (v, 1.0),
                        None => return self.type_error("Reduce of empty iterator with no initial value"),
                    }
                } else {
                    (a(1), 0.0)
                };
                while let Some(v) = self.step_direct(&d)? {
                    let r = self.call(&f, V::Undef, vec![acc, v, V::Num(counter)]);
                    acc = self.close_if_abrupt(&d.it, r)?;
                    counter += 1.0;
                }
                Ok(acc)
            }
            "iter.toArray" => {
                let o = self.helper_this(this, "toArray")?;
                let d = self.direct(&o)?;
                let mut out = Vec::new();
                while let Some(v) = self.step_direct(&d)? {
                    out.push(v);
                }
                Ok(self.array(out))
            }
            "iter.forEach" | "iter.some" | "iter.every" | "iter.find" => {
                let o = self.helper_this(this, &name[5..])?;
                let f = a(0);
                self.callable_or_close(&o, &f)?;
                let d = self.direct(&o)?;
                let mut counter = 0.0;
                while let Some(v) = self.step_direct(&d)? {
                    let r = self.call(&f, V::Undef, vec![v.clone(), V::Num(counter)]);
                    let r = self.close_if_abrupt(&d.it, r)?;
                    counter += 1.0;
                    let stop = match name {
                        "iter.some" => r.truthy().then_some(V::Bool(true)),
                        "iter.every" => (!r.truthy()).then_some(V::Bool(false)),
                        "iter.find" => r.truthy().then_some(v),
                        _ => None,
                    };
                    if let Some(answer) = stop {
                        return self.close_direct(&d.it, Ok(answer));
                    }
                }
                Ok(match name {
                    "iter.some" => V::Bool(false),
                    "iter.every" => V::Bool(true),
                    _ => V::Undef,
                })
            }
            _ => self.unsupported(name),
        }
    }

    /// What `Iterator.from` returns for an iterator that does not inherit from `Iterator.prototype`: an object that
    /// does, forwarding `next` and `return` to it.
    fn wrap_for_valid_iterator(&self, d: Direct) -> V {
        if let Some(V::Obj(o)) = self.natives.borrow().get("%WrapForValidIteratorPrototype%") {
            return self.wrap_object(d.it, d.next, o.clone());
        }
        let p = O::new(super::value::Kind::Plain, Some(self.iterator_prototype()));
        self.natives
            .borrow_mut()
            .insert("%WrapForValidIteratorPrototype%", V::Obj(p.clone()));
        self.builtin_method(&p, "next", "wrap.next", 0);
        self.builtin_method(&p, "return", "wrap.return", 0);
        self.wrap_object(d.it, d.next, p)
    }

    /// `Iterator.prototype`, `Iterator.from` and the rest of what the `Iterator` global holds.
    pub(crate) fn iterator_static(&self, key: &str) -> Option<V> {
        match key {
            "prototype" => Some(V::Obj(self.iterator_prototype())),
            "from" => Some(self.native("Iterator.from")),
            "concat" => Some(self.native("Iterator.concat")),
            _ => None,
        }
    }
}
