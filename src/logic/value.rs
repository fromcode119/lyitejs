//! JavaScript values and the language's own rules for them: truthiness, `String(x)`, `Number(x)`, equality,
//! `typeof`, and objects with prototypes, getters and insertion order.

use super::regexp::Re;
use serde_json::Value as J;
use std::cell::{Cell, RefCell};

use smallvec::SmallVec;
use std::rc::{Rc, Weak};

use super::ir::{Cls, Func};
use crate::js_number;

/// The tag takes a whole word: with a one-byte tag, a value moved right after it was made was read back as one
/// wide load over several narrow stores, which stalls the processor; the size is the same either way.
#[derive(Clone)]
#[repr(u64)]
pub enum V {
    Undef,
    Null,
    Bool(bool),
    Num(f64),
    Str(Rc<str>),
    Obj(O),
}

#[derive(Clone)]
pub struct O(pub Rc<RefCell<Data>>);

pub struct Data {
    pub kind: Kind,
    pub props: super::props::Props,
    pub proto: Option<O>,
    pub frozen: bool,
    /// The last collection that found this object reachable.
    pub mark: Cell<u32>,
}

#[derive(Clone)]
pub enum Slot {
    Data(V),
    Accessor(Option<V>, Option<V>),
}

pub struct Closure {
    pub func: Rc<Func>,
    pub env: Rc<Scope>,
    /// An arrow function's `this`, fixed where it was created.
    pub this: Option<V>,
    /// The object `super` looks above: the prototype (or class) a method was defined on.
    pub home: Option<O>,
}

pub struct ClassData {
    pub cls: Rc<Cls>,
    pub env: Rc<Scope>,
    pub parent: Option<V>,
    pub prototype: O,
    pub name: Rc<str>,
}

pub enum Kind {
    Plain,
    Array(Vec<V>),
    Func(Rc<Closure>),
    Class(Rc<ClassData>),
    /// A built-in function, with the value it was read from when it is a method.
    Native(&'static str, Option<V>),
    Bound(V, V, Vec<V>),
    Regex(Rc<Re>, Rc<str>, Rc<str>, usize),
    Map(Vec<(V, V)>),
    Set(Vec<V>),
    Date(f64),
    Element,
    Symbol(Rc<str>),
    Proxy(V, V),
    Context,
    Error,
    Promise(super::promise::PState),
}

/// The names a scope declares, worked out once when the program is loaded (see `resolve.rs`): each has a slot.
pub struct Layout {
    pub names: Box<[Rc<str>]>,
}

impl Layout {
    pub fn slot_of(&self, name: &str) -> Option<usize> {
        self.names.iter().position(|n| &**n == name)
    }
}

thread_local! {
    /// The layout of a scope nothing was worked out for: every name it gets is kept by name.
    static DYNAMIC: Rc<Layout> = Rc::new(Layout { names: Box::new([]) });
}

pub struct Scope {
    pub layout: Rc<Layout>,
    /// One value per name of the layout; `None` until its declaration has run.
    pub slots: RefCell<SmallVec<[Option<V>; 4]>>,
    /// Names the layout does not have, kept by name.
    pub extra: RefCell<Vec<(Rc<str>, V)>>,
    /// Whether `extra` holds anything: read on every variable access that passes this scope.
    pub has_extra: Cell<bool>,
    pub parent: Option<Rc<Scope>>,
    /// The last collection that found this scope reachable.
    pub mark: Cell<u32>,
    /// Whether the collector tracks it: only a scope a closure or class keeps can be part of a cycle.
    pub tracked: Cell<bool>,
}

/// Where a variable reference lives, as the loader worked it out: so many scopes up, in this slot of a scope with
/// this layout.
pub struct Resolved {
    pub hops: u32,
    pub slot: u32,
    pub layout: Rc<Layout>,
}

impl Scope {
    fn make(layout: Rc<Layout>, parent: Option<Rc<Scope>>) -> Rc<Scope> {
        let n = layout.names.len();
        let scope = Rc::new(Scope {
            layout,
            slots: RefCell::new(SmallVec::new()),
            extra: RefCell::new(Vec::new()),
            has_extra: Cell::new(false),
            parent,
            mark: Cell::new(0),
            tracked: Cell::new(false),
        });
        // Filled where it lies: slots made on the stack first and then moved were read back before their
        // writes had landed, which stalls the processor on every call.
        {
            let mut slots = scope.slots.borrow_mut();
            if n > 4 {
                slots.reserve_exact(n);
            }
            for _ in 0..n {
                slots.push(None);
            }
        }
        scope
    }
    /// Hands this scope and the ones above it to the collector, because a closure or a class now keeps it: that
    /// is the only way a scope becomes part of a cycle (the closure is reachable from a variable of the scope).
    /// A scope no closure keeps is freed by reference counting alone.
    pub fn capture(self: &Rc<Scope>) {
        let mut cur = Some(self);
        while let Some(s) = cur {
            if s.tracked.replace(true) {
                return;
            }
            Heap::scope(s);
            cur = s.parent.as_ref();
        }
    }
    /// A scope nothing else holds any more, emptied to be used again by the next call of the same function;
    /// `None` when something still holds it (a closure made in it, the collector).
    pub fn recycle(mut scope: Rc<Scope>) -> Option<Rc<Scope>> {
        let s = Rc::get_mut(&mut scope)?;
        for slot in s.slots.get_mut().iter_mut() {
            *slot = None;
        }
        if s.has_extra.get() {
            s.extra.get_mut().clear();
            s.has_extra.set(false);
        }
        s.parent = None;
        Some(scope)
    }
    /// A recycled scope, placed under `parent`.
    pub fn reuse(mut scope: Rc<Scope>, parent: &Rc<Scope>) -> Rc<Scope> {
        if let Some(s) = Rc::get_mut(&mut scope) {
            s.parent = Some(parent.clone());
        }
        scope
    }
    pub fn root() -> Rc<Scope> {
        Scope::make(DYNAMIC.with(Rc::clone), None)
    }
    /// A scope whose names were not worked out: everything declared in it is kept by name.
    pub fn child(parent: &Rc<Scope>) -> Rc<Scope> {
        Scope::make(DYNAMIC.with(Rc::clone), Some(parent.clone()))
    }
    pub fn with_layout(parent: &Rc<Scope>, layout: &Rc<Layout>) -> Rc<Scope> {
        Scope::make(layout.clone(), Some(parent.clone()))
    }
    pub fn declare(&self, name: &Rc<str>, value: V) {
        let names = &self.layout.names;
        let slot = names
            .iter()
            .position(|n| Rc::ptr_eq(n, name))
            .or_else(|| names.iter().position(|n| n == name));
        if let Some(i) = slot {
            self.slots.borrow_mut()[i] = Some(value);
            return;
        }
        let mut extra = self.extra.borrow_mut();
        if let Some(slot) = extra.iter_mut().find(|(n, _)| n == name) {
            slot.1 = value;
        } else {
            extra.push((name.clone(), value));
            self.has_extra.set(true);
        }
    }
    /// A name declared in this scope itself, if its declaration has run.
    fn own(&self, name: &str) -> Option<V> {
        if let Some(i) = self.layout.slot_of(name) {
            if let Some(v) = &self.slots.borrow()[i] {
                return Some(v.clone());
            }
        }
        self.extra
            .borrow()
            .iter()
            .find(|(n, _)| &**n == name)
            .map(|(_, v)| v.clone())
    }
    pub fn lookup(&self, name: &str) -> Option<V> {
        let mut scope = self;
        loop {
            if let Some(v) = scope.own(name) {
                return Some(v);
            }
            scope = scope.parent.as_deref()?;
        }
    }
    pub fn assign(&self, name: &str, value: V) -> bool {
        let mut scope = self;
        loop {
            if let Some(i) = scope.layout.slot_of(name) {
                let mut slots = scope.slots.borrow_mut();
                if slots[i].is_some() {
                    slots[i] = Some(value);
                    return true;
                }
            }
            if let Some(slot) = scope.extra.borrow_mut().iter_mut().find(|(n, _)| &**n == name) {
                slot.1 = value;
                return true;
            }
            match scope.parent.as_deref() {
                Some(p) => scope = p,
                None => return false,
            }
        }
    }
    /// The scope a resolved reference points at, when the scopes on the way are the ones the loader expected;
    /// `None` sends the caller to the lookup by name.
    #[inline(always)]
    pub fn target(&self, r: &Resolved) -> Option<&Scope> {
        let mut scope = self;
        for _ in 0..r.hops {
            // A name kept by name on the way could hide the one the loader found.
            if scope.has_extra.get() {
                return None;
            }
            scope = scope.parent.as_deref()?;
        }
        Rc::ptr_eq(&scope.layout, &r.layout).then_some(scope)
    }
    /// The value of a resolved reference: its slot, or, before its declaration has run, the lookup by name from
    /// the scope above (what JavaScript scoping gives this interpreter elsewhere).
    #[inline(always)]
    pub fn get_resolved(&self, r: &Resolved, name: &str) -> Option<V> {
        let Some(t) = self.target(r) else {
            return self.lookup(name);
        };
        // SAFETY: the slots are read only for as long as it takes to clone one value, which runs no JavaScript
        // and borrows no scope, so no `borrow_mut` can start while the reference is held. A `borrow_mut` already
        // open makes this an `Err`, which then panics in `borrow` as it always did.
        let found = match unsafe { t.slots.try_borrow_unguarded() } {
            Ok(slots) => slots[r.slot as usize].clone(),
            Err(_) => t.slots.borrow()[r.slot as usize].clone(),
        };
        match found {
            Some(v) => Some(v),
            None => t.parent.as_deref().and_then(|p| p.lookup(name)),
        }
    }
    #[inline(always)]
    pub fn set_resolved(&self, r: &Resolved, name: &str, value: V) -> bool {
        if let Some(t) = self.target(r) {
            if let Some(slot) = &mut t.slots.borrow_mut()[r.slot as usize] {
                *slot = value;
                return true;
            }
        }
        self.set_by_name(r, name, value)
    }
    /// `set_resolved` when the slot cannot take the value: its declaration has not run, or the scopes on the way
    /// are not the ones the loader expected.
    #[cold]
    #[inline(never)]
    fn set_by_name(&self, r: &Resolved, name: &str, value: V) -> bool {
        match self.target(r) {
            Some(t) => t.parent.as_deref().is_some_and(|p| p.assign(name, value)),
            None => self.assign(name, value),
        }
    }
}

impl O {
    pub fn new(kind: Kind, proto: Option<O>) -> O {
        Heap::object(O(Rc::new(RefCell::new(Data {
            kind,
            props: Default::default(),
            proto,
            frozen: false,
            mark: Cell::new(0),
        }))))
    }
    /// A data property read along a chain of plain objects; `None` for anything else (an accessor, a built-in
    /// kind, the end of the chain), which the full lookup then answers.
    #[inline]
    pub fn plain_get(&self, key: &str) -> Option<V> {
        let mut next = {
            let d = self.0.borrow();
            if !matches!(d.kind, Kind::Plain) {
                return None;
            }
            match d.props.get(key) {
                Some(Slot::Data(v)) => return Some(v.clone()),
                Some(_) => return None,
                None => d.proto.clone()?,
            }
        };
        loop {
            let d = next.0.borrow();
            if !matches!(d.kind, Kind::Plain) {
                return None;
            }
            let after = match d.props.get(key) {
                Some(Slot::Data(v)) => return Some(v.clone()),
                Some(_) => return None,
                None => d.proto.clone()?,
            };
            drop(d);
            next = after;
        }
    }
    pub fn ptr_eq(&self, other: &O) -> bool {
        Rc::ptr_eq(&self.0, &other.0)
    }
    /// `set_own` with a key the caller already holds, so a new one is not allocated.
    pub fn set_own_rc(&self, key: &Rc<str>, value: V) {
        let mut d = self.0.borrow_mut();
        if let Some(slot) = d.props.get_mut(key) {
            *slot = Slot::Data(value);
        } else {
            d.props.insert(key.clone(), Slot::Data(value));
        }
    }
    pub fn set_own(&self, key: &str, value: V) {
        let mut d = self.0.borrow_mut();
        if let Some(slot) = d.props.get_mut(key) {
            *slot = Slot::Data(value);
        } else {
            d.props.insert(Rc::from(key), Slot::Data(value));
        }
    }
    pub fn own(&self, key: &str) -> Option<Slot> {
        self.0.borrow().props.get(key).cloned()
    }
    pub fn is_array(&self) -> bool {
        matches!(self.0.borrow().kind, Kind::Array(_))
    }
    pub fn is_callable(&self) -> bool {
        matches!(
            self.0.borrow().kind,
            Kind::Func(_) | Kind::Native(..) | Kind::Bound(..) | Kind::Class(_)
        )
    }
    /// Own enumerable keys in JavaScript's order: integer keys ascending, then the rest as inserted.
    pub fn keys(&self) -> Vec<Rc<str>> {
        let d = self.0.borrow();
        let mut ints: Vec<(u64, Rc<str>)> = Vec::new();
        let mut rest = Vec::new();
        if let Kind::Array(items) = &d.kind {
            for i in 0..items.len() {
                ints.push((i as u64, Rc::from(i.to_string())));
            }
        }
        for k in d.props.keys() {
            if !k.as_bytes().first().is_some_and(u8::is_ascii_digit) {
                rest.push(k.clone());
                continue;
            }
            match k.parse::<u64>() {
                Ok(n) if n.to_string() == **k => ints.push((n, k.clone())),
                _ => rest.push(k.clone()),
            }
        }
        ints.sort_by_key(|(n, _)| *n);
        ints.into_iter().map(|(_, k)| k).chain(rest).collect()
    }
}

impl V {
    pub fn str(s: &str) -> V {
        V::Str(Rc::from(s))
    }
    pub fn is_nullish(&self) -> bool {
        matches!(self, V::Undef | V::Null)
    }
    pub fn truthy(&self) -> bool {
        match self {
            V::Undef | V::Null => false,
            V::Bool(b) => *b,
            V::Num(n) => *n != 0.0 && !n.is_nan(),
            V::Str(s) => !s.is_empty(),
            V::Obj(_) => true,
        }
    }
    pub fn obj(&self) -> Option<&O> {
        match self {
            V::Obj(o) => Some(o),
            _ => None,
        }
    }
    pub fn type_of(&self) -> &'static str {
        match self {
            V::Undef => "undefined",
            V::Null => "object",
            V::Bool(_) => "boolean",
            V::Num(_) => "number",
            V::Str(_) => "string",
            V::Obj(o) => match &o.0.borrow().kind {
                Kind::Func(_) | Kind::Native(..) | Kind::Bound(..) | Kind::Class(_) => "function",
                Kind::Symbol(_) => "symbol",
                Kind::Proxy(t, _) => t.type_of(),
                _ => "object",
            },
        }
    }
    /// `Number(value)` for primitives; objects are converted by the interpreter first.
    pub fn num(&self) -> f64 {
        match self {
            V::Undef => f64::NAN,
            V::Null => 0.0,
            V::Bool(b) => *b as u8 as f64,
            V::Num(n) => *n,
            V::Str(s) => str_to_num(s),
            V::Obj(o) => match &o.0.borrow().kind {
                Kind::Date(t) => *t,
                Kind::Array(items) if items.is_empty() => 0.0,
                Kind::Array(items) if items.len() == 1 => items[0].num(),
                _ => f64::NAN,
            },
        }
    }
    pub fn from_json(j: &J) -> V {
        match j {
            J::Null => V::Null,
            J::Bool(b) => V::Bool(*b),
            J::Number(n) => V::Num(n.as_f64().unwrap_or(f64::NAN)),
            J::String(s) => V::str(s),
            J::Array(items) => V::Obj(O::new(Kind::Array(items.iter().map(V::from_json).collect()), None)),
            J::Object(map) => {
                let o = O::new(Kind::Plain, None);
                let props: Vec<(Rc<str>, Slot)> = map
                    .iter()
                    .map(|(k, v)| (Rc::from(k.as_str()), Slot::Data(V::from_json(v))))
                    .collect();
                o.0.borrow_mut().props.extend(props);
                V::Obj(o)
            }
        }
    }
}

pub fn str_to_num(s: &str) -> f64 {
    let t = s.trim_matches(|c: char| c.is_whitespace() || c == '\u{feff}');
    if t.is_empty() {
        return 0.0;
    }
    match t {
        "Infinity" | "+Infinity" => return f64::INFINITY,
        "-Infinity" => return f64::NEG_INFINITY,
        _ => {}
    }
    let lower = t.to_ascii_lowercase();
    for (prefix, radix) in [("0x", 16), ("0o", 8), ("0b", 2)] {
        if let Some(rest) = lower.strip_prefix(prefix) {
            return u64::from_str_radix(rest, radix).map(|n| n as f64).unwrap_or(f64::NAN);
        }
    }
    if t.chars()
        .any(|c| !(c.is_ascii_digit() || matches!(c, '.' | 'e' | 'E' | '+' | '-')))
    {
        return f64::NAN;
    }
    t.parse::<f64>().unwrap_or(f64::NAN)
}

pub fn num_to_str(n: f64) -> String {
    js_number(n)
}

/// `===`
pub fn strict_eq(a: &V, b: &V) -> bool {
    match (a, b) {
        (V::Undef, V::Undef) | (V::Null, V::Null) => true,
        (V::Bool(x), V::Bool(y)) => x == y,
        (V::Num(x), V::Num(y)) => x == y,
        (V::Str(x), V::Str(y)) => x == y,
        (V::Obj(x), V::Obj(y)) => x.ptr_eq(y),
        _ => false,
    }
}

/// SameValueZero: `===` except NaN equals NaN (Map, Set, `includes`).
pub fn same_value_zero(a: &V, b: &V) -> bool {
    match (a, b) {
        (V::Num(x), V::Num(y)) if x.is_nan() && y.is_nan() => true,
        _ => strict_eq(a, b),
    }
}

/// Every object and scope a long-lived world allocates, so what a render leaves behind can be freed even when it
/// refers to itself in a cycle (a closure and the scope it closes over), which reference counting alone never frees.
#[derive(Default)]
pub struct Heap {
    pub objects: RefCell<Vec<Weak<RefCell<Data>>>>,
    pub scopes: RefCell<Vec<Weak<Scope>>>,
    /// The `WeakMap`s and `WeakSet`s: an entry stays only while its key is reachable some other way.
    pub weak: RefCell<Vec<Weak<RefCell<Data>>>>,
    /// The number of the current collection; what carries it in `mark` was reached by it.
    pub epoch: Cell<u32>,
}

thread_local! {
    /// The heap of the world rendering on this thread, if any; a one-off render registers nothing.
    static CURRENT: RefCell<Option<Rc<Heap>>> = const { RefCell::new(None) };
}

impl Heap {
    /// Makes `heap` the one new objects and scopes on this thread belong to, until the returned guard drops.
    pub fn enter(heap: &Rc<Heap>) -> HeapGuard {
        let previous = CURRENT.with(|c| c.replace(Some(heap.clone())));
        HeapGuard(previous)
    }

    fn object(o: O) -> O {
        CURRENT.with(|c| {
            if let Some(h) = &*c.borrow() {
                h.objects.borrow_mut().push(Rc::downgrade(&o.0));
            }
        });
        o
    }

    fn scope(s: &Rc<Scope>) {
        CURRENT.with(|c| {
            if let Some(h) = &*c.borrow() {
                h.scopes.borrow_mut().push(Rc::downgrade(s));
            }
        });
    }

    /// Marks `o`, a `WeakMap` or `WeakSet`, as holding its keys weakly.
    pub fn weak_container(o: &O) {
        CURRENT.with(|c| {
            if let Some(h) = &*c.borrow() {
                h.weak.borrow_mut().push(Rc::downgrade(&o.0));
            }
        });
    }

    pub fn len(&self) -> usize {
        self.objects.borrow().len() + self.scopes.borrow().len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

pub struct HeapGuard(Option<Rc<Heap>>);

impl Drop for HeapGuard {
    fn drop(&mut self) {
        let previous = self.0.take();
        CURRENT.with(|c| *c.borrow_mut() = previous);
    }
}
