//! JavaScript values and the language's own rules for them: truthiness, `String(x)`, `Number(x)`, equality,
//! `typeof`, and objects with prototypes, getters and insertion order.

use indexmap::IndexMap;
use super::regexp::Re;
use serde_json::Value as J;
use std::cell::{Cell, RefCell};

use smallvec::SmallVec;
use std::rc::{Rc, Weak};

use super::ir::{Cls, Func};
use crate::js_number;

#[derive(Clone)]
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
    pub props: IndexMap<Rc<str>, Slot, foldhash::fast::RandomState>,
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

pub struct Scope {
    /// A few variables live in the scope itself, so most scopes are one allocation.
    pub vars: RefCell<SmallVec<[(Rc<str>, V); 4]>>,
    pub parent: Option<Rc<Scope>>,
    /// The last collection that found this scope reachable.
    pub mark: Cell<u32>,
}

impl Scope {
    pub fn root() -> Rc<Scope> {
        Heap::scope(Rc::new(Scope { vars: RefCell::new(SmallVec::new()), parent: None, mark: Cell::new(0) }))
    }
    pub fn child(parent: &Rc<Scope>) -> Rc<Scope> {
        Heap::scope(Rc::new(Scope { vars: RefCell::new(SmallVec::new()), parent: Some(parent.clone()), mark: Cell::new(0) }))
    }
    pub fn declare(&self, name: &Rc<str>, value: V) {
        let mut vars = self.vars.borrow_mut();
        if let Some(slot) = vars.iter_mut().find(|(n, _)| n == name) {
            slot.1 = value;
        } else {
            vars.push((name.clone(), value));
        }
    }
    pub fn lookup(&self, name: &str) -> Option<V> {
        let mut scope = self;
        loop {
            if let Some((_, v)) = scope.vars.borrow().iter().find(|(n, _)| &**n == name) {
                return Some(v.clone());
            }
            scope = scope.parent.as_deref()?;
        }
    }
    pub fn assign(&self, name: &str, value: V) -> bool {
        let mut scope = self;
        loop {
            if let Some(slot) = scope.vars.borrow_mut().iter_mut().find(|(n, _)| &**n == name) {
                slot.1 = value;
                return true;
            }
            match scope.parent.as_deref() {
                Some(p) => scope = p,
                None => return false,
            }
        }
    }
}

impl O {
    pub fn new(kind: Kind, proto: Option<O>) -> O {
        Heap::object(O(Rc::new(RefCell::new(Data { kind, props: IndexMap::default(), proto, frozen: false, mark: Cell::new(0) }))))
    }
    pub fn ptr_eq(&self, other: &O) -> bool {
        Rc::ptr_eq(&self.0, &other.0)
    }
    /// `set_own` with a key the caller already holds, so a new one is not allocated.
    pub fn set_own_rc(&self, key: &Rc<str>, value: V) {
        let mut d = self.0.borrow_mut();
        if let Some(slot) = d.props.get_mut(&**key) {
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
        matches!(self.0.borrow().kind, Kind::Func(_) | Kind::Native(..) | Kind::Bound(..) | Kind::Class(_))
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
                let props: Vec<(Rc<str>, Slot)> = map.iter().map(|(k, v)| (Rc::from(k.as_str()), Slot::Data(V::from_json(v)))).collect();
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
    if t.chars().any(|c| !(c.is_ascii_digit() || matches!(c, '.' | 'e' | 'E' | '+' | '-'))) {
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

    fn scope(s: Rc<Scope>) -> Rc<Scope> {
        CURRENT.with(|c| {
            if let Some(h) = &*c.borrow() {
                h.scopes.borrow_mut().push(Rc::downgrade(&s));
            }
        });
        s
    }

    pub fn len(&self) -> usize {
        self.objects.borrow().len() + self.scopes.borrow().len()
    }
}

pub struct HeapGuard(Option<Rc<Heap>>);

impl Drop for HeapGuard {
    fn drop(&mut self) {
        let previous = self.0.take();
        CURRENT.with(|c| *c.borrow_mut() = previous);
    }
}
