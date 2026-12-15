//! JavaScript values and the language's own rules for them: truthiness, `String(x)`, `Number(x)`, equality,
//! `typeof`, and objects with prototypes, getters and insertion order.

use super::regexp::Re;
use super::sealed::{Shared, SharedWeak};
use crate::logic::jstr::Str;
use serde_json::Value as J;
use std::cell::{Cell, RefCell};

use smallvec::SmallVec;
use std::rc::Rc;

use super::ir::{Cls, Func};
use super::props::{Hashed, Props, Shape};
use crate::js_number;

/// The tag takes a whole word: with a one-byte tag, a value moved right after it was made was read back as one
/// wide load over several narrow stores, which stalls the processor; the size is the same either way.
#[repr(u64)]
pub enum V {
    Undef,
    Null,
    Bool(bool),
    Num(f64),
    Str(Str),
    Obj(O),
}

impl Clone for V {
    /// A value without an owner to count is copied as it is; only a string or an object adds an owner. Copying is
    /// most of what a call does with its arguments, and one test is cheaper than a jump through every variant.
    #[inline(always)]
    fn clone(&self) -> V {
        match self {
            V::Str(s) => V::Str(s.clone()),
            V::Obj(o) => V::Obj(o.clone()),
            // SAFETY: the other variants hold only `bool` and `f64`, which are `Copy`: a bitwise copy of the value
            // is a valid, independent value, and nothing is owned twice.
            _ => unsafe { std::ptr::read(self) },
        }
    }
}

#[derive(Clone)]
pub struct O(pub Shared<DataCell>);

/// What an object holds. Read as a `RefCell` is, except that a read of a sealed object ([`Shared::seal`]) writes
/// nothing to it: such an object is kept by a world, or by the process a server was made from, and every page it is
/// on stays as it was. Its open reads are listed by the thread instead ([`OPEN`]), so a write while one is open is
/// refused as `RefCell` refuses it.
pub struct DataCell(RefCell<Data>);

/// How many reads of sealed objects a thread lists at once; a read past it is counted in the object, as any other.
const OPEN_MAX: usize = 32;

thread_local! {
    /// The sealed objects this thread is reading now, by address, the latest last.
    static OPEN: (Cell<usize>, std::cell::UnsafeCell<[usize; OPEN_MAX]>) =
        const { (Cell::new(0), std::cell::UnsafeCell::new([0; OPEN_MAX])) };
}

/// A read of a [`DataCell`].
pub enum DataRef<'a> {
    Counted(std::cell::Ref<'a, Data>),
    /// A read of a sealed object, listed in [`OPEN`] until it ends.
    Kept(&'a Data, *const DataCell),
}

impl std::ops::Deref for DataRef<'_> {
    type Target = Data;
    #[inline]
    fn deref(&self) -> &Data {
        match self {
            DataRef::Counted(d) => d,
            DataRef::Kept(d, _) => d,
        }
    }
}

impl Drop for DataRef<'_> {
    #[inline]
    fn drop(&mut self) {
        if let DataRef::Kept(_, cell) = self {
            let cell = *cell as usize;
            OPEN.with(|(len, list)| {
                // SAFETY: only this thread touches its list, and nothing here calls out.
                let list = unsafe { &mut *list.get() };
                let n = len.get();
                // Reads end in the order they began, nearly always: the last is looked at first.
                if let Some(i) = (0..n).rev().find(|&i| list[i] == cell) {
                    list[i] = list[n - 1];
                    len.set(n - 1);
                }
            });
        }
    }
}

impl DataCell {
    #[inline]
    fn new(data: Data) -> DataCell {
        DataCell(RefCell::new(data))
    }

    #[inline]
    fn sealed(&self) -> bool {
        // SAFETY: a `DataCell` is only ever made inside a `Shared` (`O::new`, `O::plain`).
        unsafe { Shared::holds_sealed(self) }
    }

    /// A read of this sealed object, listed in [`OPEN`]; `None` when the list is full or a write is open.
    #[inline]
    fn kept(&self) -> Option<DataRef<'_>> {
        // SAFETY: a read; the cell refuses it while a write is open.
        let data = unsafe { self.0.try_borrow_unguarded() }.ok()?;
        let me = self as *const DataCell;
        OPEN.with(|(len, list)| {
            let n = len.get();
            if n == OPEN_MAX {
                return None;
            }
            // SAFETY: only this thread touches its list, and nothing here calls out.
            unsafe { (*list.get())[n] = me as usize };
            len.set(n + 1);
            Some(DataRef::Kept(data, me))
        })
    }

    /// Whether this thread has a read of this object open without a count.
    #[inline]
    fn read_open(&self) -> bool {
        let me = self as *const DataCell as usize;
        OPEN.with(|(len, list)| {
            // SAFETY: only this thread touches its list.
            let list = unsafe { &*list.get() };
            list[..len.get()].contains(&me)
        })
    }

    #[inline]
    pub fn borrow(&self) -> DataRef<'_> {
        if self.sealed() {
            if let Some(read) = self.kept() {
                return read;
            }
        }
        DataRef::Counted(self.0.borrow())
    }

    #[inline]
    pub fn try_borrow(&self) -> Result<DataRef<'_>, std::cell::BorrowError> {
        if self.sealed() {
            if let Some(read) = self.kept() {
                return Ok(read);
            }
        }
        self.0.try_borrow().map(DataRef::Counted)
    }

    #[inline]
    pub fn borrow_mut(&self) -> std::cell::RefMut<'_, Data> {
        if self.sealed() && self.read_open() {
            panic!("already borrowed: an object written while it is read");
        }
        self.0.borrow_mut()
    }

    #[inline]
    pub fn try_borrow_mut(&self) -> Result<std::cell::RefMut<'_, Data>, std::cell::BorrowMutError> {
        if self.sealed() && self.read_open() {
            // The cell's own refusal: a counted read held while asking.
            let _read = self.0.borrow();
            return self.0.try_borrow_mut();
        }
        self.0.try_borrow_mut()
    }

    /// # Safety
    ///
    /// As `RefCell::try_borrow_unguarded`.
    #[inline]
    pub unsafe fn try_borrow_unguarded(&self) -> Result<&Data, std::cell::BorrowError> {
        unsafe { self.0.try_borrow_unguarded() }
    }
}

pub struct Data {
    pub kind: Kind,
    pub props: Props,
    pub proto: Option<O>,
    /// The last collection that found this object reachable.
    pub mark: Cell<u32>,
    /// Own keys whose attributes are not the default (enumerable, writable, configurable), with what they are
    /// instead ([`NO_ENUM`], [`NO_WRITE`], [`NO_CONFIG`], [`GONE`]). Nearly every object has none.
    pub attrs: Option<Box<Attrs>>,
    /// Its place in the heap of the world that made it ([`Heap::object`]), in the low bits, and three flags above
    /// it ([`Data::frozen`], [`Data::closed`], [`Data::bare`]): kept apart, the flags made every object 8 bytes
    /// larger.
    bits: Cell<u32>,
}

const FROZEN: u32 = 1 << 31;
const CLOSED: u32 = 1 << 30;
const BARE: u32 = 1 << 29;
/// The bits of [`Data::bits`] that hold the heap place; all of them set is no place.
const PLACE: u32 = BARE - 1;

/// The place of an object or scope no heap tracks.
pub const NO_SLOT: u32 = u32::MAX;

impl Drop for Data {
    fn drop(&mut self) {
        let slot = self.slot();
        if slot != NO_SLOT {
            Heap::release(slot, |h| &h.objects);
        }
    }
}

/// Own keys and their attributes ([`Data::attrs`]).
pub type Attrs = Vec<(Str, u8)>;

/// Not enumerable: skipped by `Object.keys`, spreads and `for…in`.
pub const NO_ENUM: u8 = 1;
/// Not writable: an assignment to it fails.
pub const NO_WRITE: u8 = 2;
/// Not configurable: it cannot be deleted, and its attributes cannot be changed.
pub const NO_CONFIG: u8 = 4;
/// A property an object of its kind has without storing it (a function's `length` or `name`), deleted.
pub const GONE: u8 = 8;
/// An array item that is a getter or a setter: the accessor is kept among the array's properties under the
/// item's key, and the item itself holds `undefined`. Every path that reads items in place checks for it.
pub const ITEM_ACCESSOR: u8 = 16;

impl Data {
    /// A data of no kind, nothing in it and no place in a heap.
    pub fn bare_data(kind: Kind, props: Props, proto: Option<O>) -> Data {
        Data {
            kind,
            props,
            proto,
            mark: Cell::new(0),
            attrs: None,
            bits: Cell::new(PLACE),
        }
    }

    /// `Object.freeze`: no property can be added, changed or removed.
    #[inline]
    pub fn frozen(&self) -> bool {
        self.bits.get() & FROZEN != 0
    }

    /// Not extensible (`Object.preventExtensions`, `seal`, `freeze`): no property can be added.
    #[inline]
    pub fn closed(&self) -> bool {
        self.bits.get() & CLOSED != 0
    }

    /// Inherits nothing, not even what its kind's built-in prototype gives (`Object.create(null)`): `proto` is
    /// `None` for it as for an object that inherits only from that prototype.
    #[inline]
    pub fn bare(&self) -> bool {
        self.bits.get() & BARE != 0
    }

    pub fn set_frozen(&self, on: bool) {
        self.flag(FROZEN, on)
    }

    pub fn set_closed(&self, on: bool) {
        self.flag(CLOSED, on)
    }

    pub fn set_bare(&self, on: bool) {
        self.flag(BARE, on)
    }

    fn flag(&self, bit: u32, on: bool) {
        let b = self.bits.get();
        self.bits.set(if on { b | bit } else { b & !bit });
    }

    /// Its place in the heap of the world that made it ([`Heap::object`]), or [`NO_SLOT`].
    #[inline]
    pub fn slot(&self) -> u32 {
        match self.bits.get() & PLACE {
            PLACE => NO_SLOT,
            s => s,
        }
    }

    fn set_slot(&self, slot: u32) {
        assert!(slot < PLACE, "more objects than a heap can place");
        self.bits.set(self.bits.get() & !PLACE | slot);
    }

    /// The attributes of own key `key` as stored, without what `frozen` adds.
    #[inline]
    pub fn stored_attr(&self, key: &str) -> u8 {
        match &self.attrs {
            Some(a) => a.iter().find(|(k, _)| &**k == key).map_or(0, |(_, b)| *b),
            None => 0,
        }
    }

    /// The attributes of own key `key` that are not the default.
    #[inline]
    pub fn attr(&self, key: &str) -> u8 {
        let stored = self.stored_attr(key);
        if self.frozen() {
            stored | NO_WRITE | NO_CONFIG
        } else {
            stored
        }
    }

    /// Sets the attributes of own key `key`.
    pub fn set_attr(&mut self, key: &str, bits: u8) {
        match &mut self.attrs {
            Some(a) => match a.iter().position(|(k, _)| &**k == key) {
                Some(i) if bits == 0 => {
                    a.remove(i);
                    if a.is_empty() {
                        self.attrs = None;
                    }
                }
                Some(i) => a[i].1 = bits,
                None if bits != 0 => a.push((super::props::intern(key), bits)),
                None => {}
            },
            None if bits != 0 => self.attrs = Some(Box::new(vec![(super::props::intern(key), bits)])),
            None => {}
        }
    }

    /// Whether some item of this array is a getter or a setter ([`ITEM_ACCESSOR`]).
    #[inline]
    pub fn item_accessors(&self) -> bool {
        self.attrs
            .as_ref()
            .is_some_and(|a| a.iter().any(|(_, b)| b & ITEM_ACCESSOR != 0))
    }

    /// The items of an array to read in place: `None` for any other object, or an array with an accessor item.
    #[inline]
    pub fn plain_items(&self) -> Option<&Vec<V>> {
        match &self.kind {
            Kind::Array(items) if self.attrs.is_none() || !self.item_accessors() => Some(items),
            _ => None,
        }
    }

    /// Takes away the accessor items at place `from` and after, which an array made shorter no longer has.
    pub fn drop_item_accessors_from(&mut self, from: usize) {
        let Some(a) = &self.attrs else { return };
        let gone: Vec<Str> = a
            .iter()
            .filter(|(k, b)| b & ITEM_ACCESSOR != 0 && k.parse::<usize>().is_ok_and(|i| i >= from))
            .map(|(k, _)| k.clone())
            .collect();
        for k in gone {
            self.props.shift_remove(&k);
            self.set_attr(&k, 0);
        }
    }

    /// Whether own key `key` is not enumerable.
    #[inline]
    pub fn is_hidden(&self, key: &str) -> bool {
        self.attrs.is_some() && self.stored_attr(key) & NO_ENUM != 0
    }

    /// Makes own key `key` enumerable or not.
    pub fn set_hidden(&mut self, key: &str, hide: bool) {
        let bits = self.stored_attr(key);
        self.set_attr(key, if hide { bits | NO_ENUM } else { bits & !NO_ENUM });
    }
}

#[derive(Clone)]
pub enum Slot {
    Data(V),
    /// The getter and the setter. Boxed: few properties are accessors, and held in place the pair made every
    /// property of every object twice the size of its value.
    Accessor(Box<(Option<V>, Option<V>)>),
}

impl Slot {
    /// An accessor property with these two functions.
    pub fn accessor(get: Option<V>, set: Option<V>) -> Slot {
        Slot::Accessor(Box::new((get, set)))
    }
}

pub struct Closure {
    pub func: Shared<Func>,
    pub env: Shared<Scope>,
    /// An arrow function's `this`, fixed where it was created.
    pub this: Option<V>,
    /// The object `super` looks above: the prototype (or class) a method was defined on.
    pub home: Option<O>,
}

pub struct ClassData {
    pub cls: Rc<Cls>,
    pub env: Shared<Scope>,
    pub parent: Option<V>,
    pub prototype: O,
    pub name: Str,
    /// How many properties the last instance ended its constructor with: room made for them up front.
    pub size: Cell<u32>,
}

/// A regular expression object's state ([`Kind::Regex`]).
pub struct Rx {
    pub re: Rc<Re>,
    pub src: Str,
    pub flags: Str,
    pub last: LastIndex,
}

impl Rx {
    /// A new regular expression object's state, its `lastIndex` at 0.
    pub fn kind(re: Rc<Re>, src: Str, flags: Str) -> Kind {
        Kind::Regex(Box::new(Rx {
            re,
            src,
            flags,
            last: LastIndex::At(0),
        }))
    }
}

/// A regular expression's `lastIndex`: an index while it holds one, as it does unless a program writes some
/// other value there.
#[derive(Clone)]
pub enum LastIndex {
    At(usize),
    Value(Box<V>),
}

impl LastIndex {
    pub fn new(v: V) -> LastIndex {
        match v {
            V::Num(n) if n >= 0.0 && n.fract() == 0.0 && n.is_sign_positive() && n < 9007199254740992.0 => {
                LastIndex::At(n as usize)
            }
            v => LastIndex::Value(Box::new(v)),
        }
    }

    pub fn value(&self) -> V {
        match self {
            LastIndex::At(n) => V::Num(*n as f64),
            LastIndex::Value(v) => (**v).clone(),
        }
    }
}

pub enum Kind {
    Plain,
    Array(Vec<V>),
    Func(Shared<Closure>),
    Class(Shared<ClassData>),
    /// A built-in function, with the value it was read from when it is a method.
    Native(&'static str, Option<V>),
    /// A bound function: what it calls, the `this` and the arguments it was bound with.
    Bound(Box<(V, V, Vec<V>)>),
    /// A regular expression: the compiled pattern, its source, its flags and `lastIndex`.
    // Boxed: a regular expression is rare among objects, and in place it made every object larger.
    Regex(Box<Rx>),
    Map(Box<super::table::Table<(V, V)>>),
    Set(Box<super::table::Table<V>>),
    Date(f64),
    Element,
    Symbol(Str),
    /// A BigInt (`123n`): a primitive, held as a frozen object as a symbol is (see `bigint.rs`).
    BigInt(Rc<super::bigint::BigInt>),
    /// A string holding a lone surrogate, which UTF-8 cannot: its UTF-16 code units. Every other string is
    /// `V::Str`. Held in an object, as a BigInt is, so that the common value stays as it is; it is a primitive all
    /// the same (see `wtf_of`).
    Wtf(Rc<[u16]>),
    /// Its target and handler. Boxed, as a proxy is rare and in place made every object larger.
    Proxy(Box<(V, V)>),
    Context,
    Error,
    Promise(super::promise::PState),
    /// A generator, an `async` generator or an iterator helper (see `generator.rs`).
    Generator(Rc<super::generator::Gen>),
    /// A built-in object that is not a function: a prototype (`String.prototype`) or a namespace (`Math`).
    Builtin(&'static str),
    /// A primitive in an object (`new String("a")`, `Object(1)`).
    Prim(V),
    /// An `ArrayBuffer`, a typed array or a `DataView` (see `typed.rs`).
    Bytes(Box<super::typed::Bytes>),
    /// An `Intl` object (`Intl.DateTimeFormat`, `Intl.PluralRules`…) and its resolved state, which no property
    /// reaches, so a script can neither read nor forge it.
    Intl(Rc<IntlState>),
}

/// The internal slots of an `Intl` object: which service made it, its resolved options as that service encodes
/// them, and the bound `format` function once it has been read.
pub struct IntlState {
    pub service: &'static str,
    pub state: Str,
    pub format: RefCell<Option<V>>,
    /// What a service works out once from `state` and keeps (a `Segments` object's boundaries); and where an
    /// iterator over it is.
    pub cache: RefCell<Option<Rc<dyn std::any::Any>>>,
    pub cursor: std::cell::Cell<usize>,
}

impl IntlState {
    pub fn new(service: &'static str, state: impl Into<Str>) -> Rc<IntlState> {
        Rc::new(IntlState {
            service,
            state: state.into(),
            format: RefCell::new(None),
            cache: RefCell::new(None),
            cursor: std::cell::Cell::new(0),
        })
    }
}

/// The names a scope declares, worked out once when the program is loaded (see `resolve.rs`): each has a slot.
pub struct Layout {
    pub names: Box<[Str]>,
}

impl Layout {
    pub fn slot_of(&self, name: &str) -> Option<usize> {
        self.names.iter().position(|n| &**n == name)
    }
}

thread_local! {
    /// The layout of a scope nothing was worked out for: every name it gets is kept by name.
    static DYNAMIC: Shared<Layout> = Shared::new_kept(Layout { names: Box::new([]) });
}

pub struct Scope {
    pub layout: Shared<Layout>,
    /// One value per name of the layout; `None` until its declaration has run.
    pub slots: RefCell<SmallVec<[Option<V>; 4]>>,
    /// Names the layout does not have, kept by name.
    pub extra: RefCell<Vec<(Str, V)>>,
    /// Whether `extra` holds anything: read on every variable access that passes this scope.
    pub has_extra: Cell<bool>,
    pub parent: Option<Shared<Scope>>,
    /// The last collection that found this scope reachable.
    pub mark: Cell<u32>,
    /// Whether the collector tracks it: only a scope a closure or class keeps can be part of a cycle.
    pub tracked: Cell<bool>,
    /// Its place in the heap that tracks it, or [`NO_SLOT`].
    pub slot: Cell<u32>,
}

impl Drop for Scope {
    fn drop(&mut self) {
        let slot = self.slot.get();
        if slot != NO_SLOT {
            Heap::release(slot, |h| &h.scopes);
        }
    }
}

/// Where a variable reference lives, as the loader worked it out: so many scopes up, in this slot of a scope with
/// this layout.
pub struct Resolved {
    pub hops: u32,
    pub slot: u32,
    pub layout: Shared<Layout>,
}

thread_local! {
    /// What a reference to a register points at: no scope has this layout.
    static REGISTERS: Shared<Layout> = Shared::new_kept(Layout { names: Box::new([]) });
}

impl Resolved {
    /// So many hops that no scope is that far up: a name the register machine keeps in a register.
    pub const REGISTER: u32 = u32::MAX;

    /// A reference to the register machine's register `reg` (see `vm`).
    pub fn register(reg: u32) -> Resolved {
        Resolved {
            hops: Resolved::REGISTER,
            slot: reg,
            layout: REGISTERS.with(Shared::clone),
        }
    }

    /// The register it points at, for a name the register machine keeps in one.
    #[inline]
    pub fn reg(&self) -> Option<u32> {
        (self.hops == Resolved::REGISTER).then_some(self.slot)
    }
}

impl Scope {
    fn make(layout: Shared<Layout>, parent: Option<Shared<Scope>>) -> Shared<Scope> {
        let n = layout.names.len();
        let scope = Shared::new(Scope {
            layout,
            slots: RefCell::new(SmallVec::new()),
            extra: RefCell::new(Vec::new()),
            has_extra: Cell::new(false),
            parent,
            mark: Cell::new(0),
            tracked: Cell::new(false),
            slot: Cell::new(NO_SLOT),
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
    pub fn capture(this: &Shared<Scope>) {
        let mut cur = Some(this);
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
    pub fn recycle(mut scope: Shared<Scope>) -> Option<Shared<Scope>> {
        let s = Shared::get_mut(&mut scope)?;
        // One the collector emptied (it was unreachable while something still held it) has no slots to use again.
        if s.slots.get_mut().len() != s.layout.names.len() {
            return None;
        }
        for slot in s.slots.get_mut().iter_mut() {
            *slot = None;
        }
        if s.has_extra.get() {
            s.extra.get_mut().clear();
            s.has_extra.set(false);
        }
        s.parent = None;
        // No heap holds it (`get_mut` succeeded), so the next capture must register it again.
        s.tracked.set(false);
        s.slot.set(NO_SLOT);
        Some(scope)
    }
    /// A recycled scope, placed under `parent`.
    pub fn reuse(mut scope: Shared<Scope>, parent: &Shared<Scope>) -> Shared<Scope> {
        if let Some(s) = Shared::get_mut(&mut scope) {
            s.parent = Some(parent.clone());
        }
        scope
    }
    pub fn root() -> Shared<Scope> {
        Scope::make(DYNAMIC.with(Shared::clone), None)
    }
    /// A scope whose names were not worked out: everything declared in it is kept by name.
    pub fn child(parent: &Shared<Scope>) -> Shared<Scope> {
        Scope::make(DYNAMIC.with(Shared::clone), Some(parent.clone()))
    }
    pub fn with_layout(parent: &Shared<Scope>, layout: &Shared<Layout>) -> Shared<Scope> {
        Scope::make(layout.clone(), Some(parent.clone()))
    }
    pub fn declare(&self, name: &Str, value: V) {
        let names = &self.layout.names;
        let slot = names
            .iter()
            .position(|n| Str::ptr_eq(n, name))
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
    /// A name's value, from the nearest scope that declares it. A `let`, `const` or class whose declaration has not
    /// run yet is `None` (its temporal dead zone): it hides a name of the same spelling further out.
    pub fn lookup(&self, name: &str) -> Option<V> {
        let mut scope = self;
        loop {
            if let Some(i) = scope.layout.slot_of(name) {
                return scope.slots.borrow()[i].clone();
            }
            if let Some(v) = scope.own(name) {
                return Some(v);
            }
            scope = scope.parent.as_deref()?;
        }
    }
    /// Whether the nearest scope that declares `name` has not run its declaration yet: a read is then "Cannot access
    /// before initialization", not "is not defined".
    pub fn uninitialised(&self, name: &str) -> bool {
        let mut scope = self;
        loop {
            if let Some(i) = scope.layout.slot_of(name) {
                return scope.slots.borrow()[i].is_none();
            }
            if scope.extra.borrow().iter().any(|(n, _)| &**n == name) {
                return false;
            }
            match scope.parent.as_deref() {
                Some(p) => scope = p,
                None => return false,
            }
        }
    }
    pub fn assign(&self, name: &str, value: V) -> bool {
        let mut scope = self;
        loop {
            if let Some(i) = scope.layout.slot_of(name) {
                let mut slots = scope.slots.borrow_mut();
                // Before its declaration has run, the name cannot be assigned (its temporal dead zone).
                if slots[i].is_none() {
                    return false;
                }
                slots[i] = Some(value);
                return true;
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
        crate::logic::sealed::Shared::ptr_eq(&scope.layout, &r.layout).then_some(scope)
    }
    /// The value of a resolved reference: its slot, which is `None` before its declaration has run.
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
        found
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
            Some(_) => false,
            None => self.assign(name, value),
        }
    }
}

impl O {
    pub fn new(kind: Kind, proto: Option<O>) -> O {
        Heap::object(O(Shared::new(DataCell::new(Data {
            kind,
            props: Default::default(),
            proto,
            mark: Cell::new(0),
            attrs: None,
            bits: Cell::new(PLACE),
        }))))
    }
    /// A plain object with these properties.
    pub fn with_props(props: Props) -> O {
        O::plain(props, None)
    }
    /// A plain object with these properties and this prototype.
    pub fn plain(props: Props, proto: Option<O>) -> O {
        Heap::object(O(Shared::new(DataCell::new(Data {
            kind: Kind::Plain,
            props,
            proto,
            mark: Cell::new(0),
            attrs: None,
            bits: Cell::new(PLACE),
        }))))
    }
    /// A data property read along a chain of plain objects; `None` for anything else (an accessor, a built-in
    /// kind, the end of the chain), which the full lookup then answers.
    #[inline]
    pub fn plain_get<'k>(&self, key: impl Into<Hashed<'k>>) -> Option<V> {
        let key = &key.into();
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
    /// `plain_get` through a cache kept at the place in the code that reads `key`: when this object has the shape
    /// the cache saw, and the value was found on the object or on its prototype (which still has the shape it had
    /// then), the value is read from where it was, without looking for the key. `None` when the cache does not
    /// apply; the caller then reads through [`PropCache::get_and_fill`].
    #[inline]
    pub fn cached_get(&self, cache: &PropCache) -> Option<V> {
        let d = self.0.borrow();
        if d.props.shape_ptr() != cache.shape.get() || !cache.kind_ok(&d.kind) {
            return None;
        }
        let i = cache.index.get() as usize;
        let holder = cache.holder.get();
        if holder.is_null() {
            return match d.props.at(i) {
                Some(Slot::Data(v)) => Some(v.clone()),
                _ => None,
            };
        }
        let p = d.proto.as_ref()?;
        if Shared::as_ptr(&p.0) != holder {
            return None;
        }
        let pd = p.0.borrow();
        if pd.props.shape_ptr() != cache.holder_shape.get() {
            return None;
        }
        match pd.props.at(i) {
            Some(Slot::Data(v)) => Some(v.clone()),
            _ => None,
        }
    }
    pub fn ptr_eq(&self, other: &O) -> bool {
        Shared::ptr_eq(&self.0, &other.0)
    }
    /// `set_own` with a key the caller already holds, so a new one is not allocated.
    pub fn set_own_rc(&self, key: &Str, value: V) {
        self.0.borrow_mut().props.insert(key.clone(), Slot::Data(value));
    }
    pub fn set_own<'k>(&self, key: impl Into<Hashed<'k>>, value: V) {
        let key = key.into();
        let mut d = self.0.borrow_mut();
        if let Some(slot) = d.props.get_mut(&key) {
            *slot = Slot::Data(value);
        } else {
            d.props.push_new(key.to_key(), Slot::Data(value));
        }
    }
    pub fn own(&self, key: &str) -> Option<Slot> {
        self.0.borrow().props.get(key).cloned()
    }
    /// The state of an `Intl` object made by `service`, or `None` for any other object.
    pub fn intl(&self, service: &str) -> Option<Rc<IntlState>> {
        match &self.0.borrow().kind {
            Kind::Intl(s) if s.service == service => Some(s.clone()),
            _ => None,
        }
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
    pub fn keys(&self) -> Vec<Str> {
        let mut keys = self.all_keys();
        let d = self.0.borrow();
        if d.attrs.is_some() {
            keys.retain(|k| !d.is_hidden(k));
        }
        keys
    }
    /// Hides own key `key` from enumeration.
    pub fn hide(&self, key: &str) {
        self.0.borrow_mut().set_hidden(key, true);
    }
    /// Own keys, enumerable or not, in JavaScript's order: integer keys ascending, then the rest as inserted.
    pub fn all_keys(&self) -> Vec<Str> {
        let d = self.0.borrow();
        // No items and no key that reads as a number: the keys are already in order, and are copied once.
        let plain = !matches!(d.kind, Kind::Array(_) | Kind::Bytes(_) | Kind::Wtf(_))
            && !d
                .props
                .keys()
                .any(|k| k.as_bytes().first().is_some_and(u8::is_ascii_digit));
        if plain {
            let mut out = Vec::with_capacity(d.props.len());
            out.extend(d.props.keys().cloned());
            return out;
        }
        let mut ints: Vec<(u64, Str)> = Vec::new();
        let mut rest = Vec::new();
        let items = match &d.kind {
            Kind::Array(items) => items.len(),
            Kind::Bytes(_) => super::interp::Interp::typed_len(self).unwrap_or(0),
            Kind::Wtf(u) => u.len(),
            _ => 0,
        };
        for i in 0..items {
            ints.push((i as u64, Str::from(i.to_string())));
        }
        for k in d.props.keys() {
            if !k.as_bytes().first().is_some_and(u8::is_ascii_digit) {
                rest.push(k.clone());
                continue;
            }
            // An accessor item is among the items already.
            if matches!(d.kind, Kind::Array(_)) && k.parse::<usize>().is_ok_and(|i| i < items) {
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

/// Where one place in the code last found the property it reads (see [`O::cached_get`]): on an object of shape
/// `shape`, at `index` of that object, or of its prototype `holder` while that has shape `holder_shape`.
///
/// The addresses are compared; `keep` holds what they point at, so none of them can be freed and its memory reused
/// by something else while the cache names it. A shape never changes (see `props::Shape`), so a shape at the same
/// address always has the same keys.
pub struct PropCache {
    shape: Cell<*const Shape>,
    holder: Cell<*const DataCell>,
    holder_shape: Cell<*const Shape>,
    index: Cell<u32>,
    fills: Cell<u32>,
    /// Only objects whose reads go straight to their properties for this key: plain objects, and functions and
    /// classes when the key is not one they answer themselves (`length`, `name`, `prototype`).
    functions: bool,
    keep: RefCell<Kept>,
}

/// What a [`PropCache`] names, held so its address stays what it was; only ever dropped, never read.
#[allow(dead_code)]
struct Kept(
    Option<Shared<Shape>>,
    Option<Shared<Shape>>,
    Option<SharedWeak<DataCell>>,
);

/// How many times a cache is filled before its place in the code counts as seeing too many shapes to be worth it.
const MAX_FILLS: u32 = 256;

impl PropCache {
    pub fn new(key: &str) -> PropCache {
        let special = key.as_bytes().first().is_some_and(u8::is_ascii_digit)
            || matches!(key, "length" | "name" | "prototype" | "caller" | "arguments");
        PropCache {
            // A null shape is an object without keys; no index is ever found in one, so a new cache finds nothing.
            shape: Cell::new(std::ptr::null()),
            holder: Cell::new(std::ptr::null()),
            holder_shape: Cell::new(std::ptr::null()),
            index: Cell::new(u32::MAX),
            fills: Cell::new(0),
            functions: !special,
            keep: RefCell::new(Kept(None, None, None)),
        }
    }

    #[inline]
    fn kind_ok(&self, kind: &Kind) -> bool {
        match kind {
            Kind::Plain => true,
            Kind::Func(_) | Kind::Class(_) => self.functions,
            _ => false,
        }
    }

    /// `o.plain_get(key)`, remembering where the value was when it is a data property of `o` or of its prototype.
    pub fn get_and_fill<'k>(&self, o: &O, key: impl Into<Hashed<'k>>) -> Option<V> {
        let key = &key.into();
        // A place that keeps seeing objects of new shapes stops remembering: that only costs it.
        let fills = self.fills.get();
        if fills >= MAX_FILLS {
            return o.plain_get(key);
        }
        let d = o.0.borrow();
        if !matches!(d.kind, Kind::Plain) {
            return None;
        }
        if let Some(i) = d.props.find(key) {
            return match d.props.slot(i) {
                Slot::Data(v) => {
                    if let Some(shape) = d.props.shape() {
                        self.fills.set(fills + 1);
                        self.set(Some(shape), i, None);
                    }
                    Some(v.clone())
                }
                _ => None,
            };
        }
        let p = d.proto.clone()?;
        drop(d);
        let pd = p.0.borrow();
        if !matches!(pd.kind, Kind::Plain) {
            return None;
        }
        match pd.props.find(key) {
            Some(i) => match pd.props.slot(i) {
                Slot::Data(v) => {
                    let v = v.clone();
                    // The receiver may have no keys (a null shape) but must not have keys of its own.
                    let d = o.0.borrow();
                    if let (Props::Shaped(own, _), Some(held)) = (&d.props, pd.props.shape()) {
                        self.fills.set(fills + 1);
                        self.set(own.as_ref(), i, Some((&p, Some(held))));
                    }
                    Some(v)
                }
                _ => None,
            },
            None => {
                drop(pd);
                p.plain_get(key)
            }
        }
    }

    fn set(&self, shape: Option<&Shared<Shape>>, index: usize, holder: Option<(&O, Option<&Shared<Shape>>)>) {
        let ptr = |s: Option<&Shared<Shape>>| s.map_or(std::ptr::null(), Shared::as_ptr);
        self.shape.set(ptr(shape));
        self.index.set(index as u32);
        self.holder
            .set(holder.map_or(std::ptr::null(), |(h, _)| Shared::as_ptr(&h.0)));
        self.holder_shape.set(ptr(holder.and_then(|(_, s)| s)));
        *self.keep.borrow_mut() = Kept(
            shape.cloned(),
            holder.and_then(|(_, s)| s.cloned()),
            holder.map(|(h, _)| Shared::downgrade(&h.0)),
        );
    }
}

impl V {
    pub fn str(s: &str) -> V {
        V::Str(Str::from(s))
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
            // Every object is truthy but `0n`, which is a primitive here held as one.
            V::Obj(o) => !matches!(&o.0.borrow().kind, Kind::BigInt(b) if b.is_zero()),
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
                Kind::BigInt(_) => "bigint",
                Kind::Wtf(_) => "string",
                Kind::Proxy(p) => p.0.type_of(),
                Kind::Builtin("Function.prototype") => "function",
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
                Kind::Prim(v) => v.num(),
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
                // A JSON object's keys are distinct, so each is added without looking for it first.
                let mut props = Props::with_capacity(map.len());
                for (k, v) in map {
                    props.push_new(super::props::intern(k), Slot::Data(V::from_json(v)));
                }
                V::Obj(O::with_props(props))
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

impl V {
    /// The string these UTF-16 code units make: `Str` when they are well formed, `Wtf` when one is a lone
    /// surrogate.
    pub fn from_units(u: &[u16]) -> V {
        if !u.iter().any(|c| (0xd800..0xe000).contains(c)) {
            return V::Str(Str::from(String::from_utf16_lossy(u)));
        }
        match String::from_utf16(u) {
            Ok(s) => V::Str(Str::from(s)),
            Err(_) => {
                let o = O::new(Kind::Wtf(Rc::from(u)), None);
                o.0.borrow_mut().set_frozen(true);
                V::Obj(o)
            }
        }
    }

    /// The UTF-16 code units of a string value; `None` for any other value.
    pub fn units(&self) -> Option<Vec<u16>> {
        match self {
            V::Str(s) => Some(s.encode_utf16().collect()),
            v => wtf_of(v).map(|u| u.to_vec()),
        }
    }
}

/// The code units of a string with a lone surrogate on; `None` for any other value.
#[inline]
pub fn wtf_of(v: &V) -> Option<Rc<[u16]>> {
    match v {
        V::Obj(o) => match &o.0.borrow().kind {
            Kind::Wtf(u) => Some(u.clone()),
            _ => None,
        },
        _ => None,
    }
}

/// The text of a string with lone surrogates, each one given as U+FFFD, as it is written out.
pub fn lossy(u: &[u16]) -> Str {
    Str::from(String::from_utf16_lossy(u))
}

/// `===`
pub fn strict_eq(a: &V, b: &V) -> bool {
    match (a, b) {
        (V::Undef, V::Undef) | (V::Null, V::Null) => true,
        (V::Bool(x), V::Bool(y)) => x == y,
        (V::Num(x), V::Num(y)) => x == y,
        (V::Str(x), V::Str(y)) => x == y,
        (V::Obj(x), V::Obj(y)) => x.ptr_eq(y) || super::bigint::same(x, y),
        _ => false,
    }
}

/// `x` and `y` joined: one allocation and one copy.
pub fn concat(x: &str, y: &str) -> Str {
    Str::concat(x, y)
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
    pub objects: RefCell<Registry<DataCell>>,
    pub scopes: RefCell<Registry<Scope>>,
    /// The `WeakMap`s and `WeakSet`s: an entry stays only while its key is reachable some other way.
    pub weak: RefCell<Vec<SharedWeak<DataCell>>>,
    /// The number of the current collection; what carries it in `mark` was reached by it.
    pub epoch: Cell<u32>,
}

/// What a heap tracks of one kind, each at a place of its own. An object or scope gives its place back when
/// reference counting frees it, and the next one made takes it: the registry holds only what is alive, so its
/// length is the heap's, and a freed object's memory goes back to be used again at once.
pub struct Registry<T> {
    entries: Vec<Option<SharedWeak<T>>>,
    /// Places given back, the latest last.
    free: Vec<u32>,
}

impl<T> Default for Registry<T> {
    fn default() -> Self {
        Registry {
            entries: Vec::new(),
            free: Vec::new(),
        }
    }
}

impl<T> Registry<T> {
    fn add(&mut self, w: SharedWeak<T>) -> u32 {
        match self.free.pop() {
            Some(i) => {
                self.entries[i as usize] = Some(w);
                i
            }
            None => {
                self.entries.push(Some(w));
                (self.entries.len() - 1) as u32
            }
        }
    }

    /// Gives place `i` back when what is there has been freed. A place that holds something alive is left alone:
    /// an object dropped while another world's heap is current names a place of its own heap, not of that one.
    pub fn release(&mut self, i: u32) {
        if let Some(e) = self.entries.get_mut(i as usize) {
            if e.as_ref().is_some_and(|w| w.strong_count() == 0) {
                *e = None;
                self.free.push(i);
            }
        }
    }

    /// What is tracked, by place; a freed place is `None`.
    pub fn entries(&self) -> impl Iterator<Item = (u32, &SharedWeak<T>)> {
        self.entries
            .iter()
            .enumerate()
            .filter_map(|(i, e)| e.as_ref().map(|w| (i as u32, w)))
    }

    pub fn len(&self) -> usize {
        self.entries.len() - self.free.len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

thread_local! {
    /// The heap of the world rendering on this thread, if any; a one-off render registers nothing.
    static CURRENT: RefCell<Option<Rc<Heap>>> = const { RefCell::new(None) };
    /// The same heap as `CURRENT`, for what runs on every object made and freed. It has no destructor, so reading
    /// it is a plain load, at any moment, even while the thread ends.
    static ACTIVE: Cell<*const Heap> = const { Cell::new(std::ptr::null()) };
}

impl Heap {
    /// Makes `heap` the one new objects and scopes on this thread belong to, until the returned guard drops.
    pub fn enter(heap: &Rc<Heap>) -> HeapGuard {
        let previous = CURRENT.with(|c| c.replace(Some(heap.clone())));
        ACTIVE.with(|a| a.set(Rc::as_ptr(heap)));
        HeapGuard(previous)
    }

    /// Whether a world works on this thread: renders, or is being made.
    pub fn entered() -> bool {
        Heap::active(|_| ()).is_some()
    }

    /// The heap of the world rendering on this thread, if any.
    #[inline]
    fn active<R>(f: impl FnOnce(&Heap) -> R) -> Option<R> {
        let p = ACTIVE.try_with(Cell::get).ok()?;
        // SAFETY: `ACTIVE` is set together with `CURRENT`, by `enter` and `HeapGuard::drop`, to the heap `CURRENT`
        // holds an `Rc` of. While it is not null that heap is alive, and it is only ever borrowed shared.
        (!p.is_null()).then(|| f(unsafe { &*p }))
    }

    fn object(o: O) -> O {
        Heap::active(|h| {
            let slot = h.objects.borrow_mut().add(Shared::downgrade(&o.0));
            o.0.borrow().set_slot(slot);
        });
        o
    }

    fn scope(s: &Shared<Scope>) {
        Heap::active(|h| s.slot.set(h.scopes.borrow_mut().add(Shared::downgrade(s))));
    }

    /// Gives back `slot` of the current heap's registry, as what was there is being freed. When the registry is
    /// busy (the collector is reading it) the place stays, and the next collection gives it back.
    #[inline]
    fn release<T>(slot: u32, registry: impl Fn(&Heap) -> &RefCell<Registry<T>>) {
        Heap::active(|h| {
            if let Ok(mut r) = registry(h).try_borrow_mut() {
                r.release(slot);
            }
        });
    }

    /// Marks `o`, a `WeakMap` or `WeakSet`, as holding its keys weakly.
    pub fn weak_container(o: &O) {
        Heap::active(|h| h.weak.borrow_mut().push(Shared::downgrade(&o.0)));
    }

    /// Objects and scopes alive and tracked.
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
        ACTIVE.with(|a| a.set(previous.as_ref().map_or(std::ptr::null(), Rc::as_ptr)));
        // Replaced after `ACTIVE` no longer names it, as this may drop the last `Rc` of the heap.
        let left = CURRENT.with(|c| c.replace(previous));
        drop(left);
    }
}
#[cfg(test)]
mod size {
    /// What every object and value costs: a change that grows these grows every page's memory.
    #[test]
    fn objects_stay_small() {
        use super::*;
        assert!(std::mem::size_of::<V>() <= 16);
        assert!(std::mem::size_of::<Slot>() <= 16);
        // A rare kind, keys of an object's own, and the flags are kept so as to leave every object 88 bytes.
        assert!(std::mem::size_of::<Kind>() <= 32);
        assert!(std::mem::size_of::<Props>() <= 32);
        assert!(std::mem::size_of::<Data>() <= 88);
    }
}

#[cfg(test)]
mod sealed_reads {
    use super::*;

    fn object() -> O {
        O(Shared::new(DataCell::new(Data {
            kind: Kind::Plain,
            props: Default::default(),
            proto: None,
            mark: Cell::new(0),
            attrs: None,
            bits: Cell::new(PLACE),
        })))
    }

    /// A read of a sealed object writes nothing to it, and a write while it is open is refused as a counted one is.
    #[test]
    fn a_write_is_refused_while_a_sealed_object_is_read() {
        let o = object();
        Shared::seal(&o.0);
        let other = object();
        Shared::seal(&other.0);
        {
            let read = o.0.borrow();
            assert!(matches!(read, DataRef::Kept(..)));
            assert!(o.0.try_borrow_mut().is_err());
            // Another object is not this one's read.
            drop(other.0.try_borrow_mut().expect("another object is written"));
            let again = o.0.borrow();
            drop(read);
            assert!(o.0.try_borrow_mut().is_err());
            drop(again);
        }
        drop(o.0.try_borrow_mut().expect("written once no read is open"));
        let read = o.0.borrow();
        let refused = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| drop(o.0.borrow_mut())));
        assert!(refused.is_err());
        drop(read);
        // An object not sealed is counted as before.
        let plain = object();
        let read = plain.0.borrow();
        assert!(matches!(read, DataRef::Counted(_)));
        assert!(plain.0.try_borrow_mut().is_err());
    }
}
