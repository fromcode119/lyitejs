//! An object's own properties, in the order they were added.
//!
//! Objects built the same way share their keys: every object one object literal makes, every instance a
//! constructor fills with the same `this.x = ...` lines. Their keys live in a [`Shape`] and each object holds only
//! its values, so a place in the code that reads one property of objects of one shape can remember where the
//! value is (`compile.rs`) instead of looking for the key.
//!
//! An object that is not built that way (a dictionary filled from data, an object a key was deleted from) keeps
//! its keys beside its values in one list of its own.
//!
//! Most objects a render makes have a few keys, so keys are one list searched from the front: no hashing. Past
//! [`SMALL`] keys a hash index from key to position is added, so a large object (a dictionary of translations) is
//! still read in constant time.

use std::cell::{Cell, RefCell, UnsafeCell};
use std::collections::{HashMap, HashSet};
use std::mem::MaybeUninit;
use std::rc::Rc;

use foldhash::fast::RandomState;

use super::value::Slot;

/// Up to this many keys an object is searched without an index.
const SMALL: usize = 16;

/// Shapes with more keys than this are not shared: an object that large is a dictionary, built from data.
const SHARED_KEYS: usize = 32;
/// The most shapes one shape leads to by adding a key; past it, an object that adds another key gets keys of its
/// own. Keys made from data (`o[id] = ...`) would otherwise grow the shared shapes without bound.
const SHARED_NEXT: usize = 256;
/// The most shared shapes a thread makes, for the same reason.
const SHARED_MAX: usize = 1 << 15;

/// A key as an index holds it, compared as [`same`] compares keys: by address first, then by text without a call
/// to `memcmp`.
#[derive(Clone)]
pub struct Key(Rc<str>);

/// The text a lookup asks for, as the index compares it.
#[repr(transparent)]
struct KeyText(str);

impl KeyText {
    fn of(s: &str) -> &KeyText {
        // SAFETY: `KeyText` is `repr(transparent)` over `str`, so a `&str` and a `&KeyText` have the same layout
        // and pointer metadata, and the reference keeps the lifetime of the text it was made from.
        unsafe { &*(s as *const str as *const KeyText) }
    }
}

impl std::borrow::Borrow<KeyText> for Key {
    fn borrow(&self) -> &KeyText {
        KeyText::of(&self.0)
    }
}

impl std::hash::Hash for KeyText {
    fn hash<H: std::hash::Hasher>(&self, h: &mut H) {
        self.0.hash(h)
    }
}

impl std::hash::Hash for Key {
    fn hash<H: std::hash::Hasher>(&self, h: &mut H) {
        // As `KeyText` hashes, which `Borrow` requires.
        self.0.hash(h)
    }
}

impl PartialEq for KeyText {
    fn eq(&self, other: &KeyText) -> bool {
        self.0.len() == other.0.len()
            && (std::ptr::eq(self.0.as_ptr(), other.0.as_ptr()) || same_text(self.0.as_bytes(), other.0.as_bytes()))
    }
}
impl Eq for KeyText {}

impl PartialEq for Key {
    fn eq(&self, other: &Key) -> bool {
        KeyText::of(&self.0) == KeyText::of(&other.0)
    }
}
impl Eq for Key {}

type Index = HashMap<Key, u32, RandomState>;

fn index_of<'a>(keys: impl Iterator<Item = &'a Rc<str>>, len: usize) -> Index {
    let mut index = HashMap::with_capacity_and_hasher(len * 2, RandomState::default());
    for (i, k) in keys.enumerate() {
        index.insert(Key(k.clone()), i as u32);
    }
    index
}

#[inline]
fn lookup(index: &Index, key: &str) -> Option<usize> {
    index.get(KeyText::of(key)).map(|&i| i as usize)
}

/// The keys objects built the same way share, in order. A shape is never changed: adding a key leads to another
/// shape, kept in `next`, so every object that adds the same keys in the same order ends with the same shape.
///
/// The shapes one object goes through as it gains keys hold the same keys, each one more than the last, so they
/// share one list ([`Chain`]) and each knows how much of it is its own: copied per shape, a chain of thirty keys
/// held thirty lists, the longest ones with an index each.
pub struct Shape {
    chain: Rc<Chain>,
    len: usize,
    next: RefCell<Next>,
}

/// The keys of a run of shapes, each the one before with a key added. Keys are only ever added at the end, after
/// the last one a shape holds, and never moved, so what a shape reads of the list does not change under it.
struct Chain {
    keys: Box<[UnsafeCell<MaybeUninit<Rc<str>>>]>,
    /// How many of `keys` are written.
    len: Cell<usize>,
    /// From key to place, once the list is longer than [`SMALL`]: a shape finds its own keys among them by their
    /// place, which is before its length.
    // Boxed so a short list (nearly all) carries one pointer, not a whole map.
    #[allow(clippy::box_collection)]
    index: RefCell<Option<Box<Index>>>,
}

impl Chain {
    fn new(capacity: usize) -> Chain {
        Chain {
            keys: (0..capacity).map(|_| UnsafeCell::new(MaybeUninit::uninit())).collect(),
            len: Cell::new(0),
            index: RefCell::new(None),
        }
    }

    /// The first `n` keys, which are written.
    #[inline]
    fn keys(&self, n: usize) -> &[Rc<str>] {
        debug_assert!(n <= self.len.get());
        // SAFETY: the first `len` entries are written and never written again, `UnsafeCell<MaybeUninit<T>>` has the
        // layout of `T`, and an entry is written only past `len`, through its own cell, never one read here.
        unsafe { std::slice::from_raw_parts(self.keys.as_ptr().cast::<Rc<str>>(), n) }
    }

    /// Writes `key` after the last key; the caller knows there is room and that it is not in the list.
    fn push(&self, key: Rc<str>) {
        let at = self.len.get();
        // SAFETY: entry `at` is past every written one, so nothing reads it; it is written once.
        unsafe { (*self.keys[at].get()).write(key) };
        self.len.set(at + 1);
        let mut index = self.index.borrow_mut();
        match &mut *index {
            Some(index) => {
                index.insert(Key(self.keys(at + 1)[at].clone()), at as u32);
            }
            None if at + 1 > SMALL => *index = Some(Box::new(index_of(self.keys(at + 1).iter(), at + 1))),
            None => {}
        }
    }
}

impl Drop for Chain {
    fn drop(&mut self) {
        for k in &mut self.keys[..self.len.get()] {
            // SAFETY: the first `len` entries are written, and dropped once, here.
            unsafe { k.get_mut().assume_init_drop() };
        }
    }
}

/// The shapes one shape leads to, by the key added: a list while there are few, a map past [`SMALL`]. The one
/// taken last is checked first, by the key's address: objects made in a loop add the same keys again and again.
///
/// Every shared shape has one, and most lead to one shape or none: so the list holds exactly what it has, the map
/// is boxed, and the last one taken is its place in the list rather than a second copy of the entry.
struct Next {
    list: Vec<(Rc<str>, Rc<Shape>)>,
    // Boxed so a shape that leads to few others (nearly all) carries one pointer, not a whole map.
    #[allow(clippy::box_collection)]
    map: Option<Box<HashMap<Key, Rc<Shape>, RandomState>>>,
    last: u32,
}

impl Default for Next {
    fn default() -> Next {
        Next {
            list: Vec::new(),
            map: None,
            last: u32::MAX,
        }
    }
}

thread_local! {
    /// The shape of an object with no keys, where every shape starts.
    static EMPTY: Rc<Shape> = Rc::new(Shape { chain: Rc::new(Chain::new(0)), len: 0, next: RefCell::new(Next::default()) });
    static SHARED: Cell<usize> = const { Cell::new(0) };
}

impl Shape {
    /// The keys, in order.
    #[inline]
    pub fn keys(&self) -> &[Rc<str>] {
        self.chain.keys(self.len)
    }

    #[inline]
    fn find(&self, key: &str) -> Option<usize> {
        if self.len > SMALL {
            // The index holds the whole list; a key past this shape's own is another shape's.
            return self
                .chain
                .index
                .borrow()
                .as_ref()
                .and_then(|index| lookup(index, key))
                .filter(|&i| i < self.len);
        }
        self.keys().iter().position(|k| same(k, key))
    }

    /// The shape with `key` added after these keys; `None` when no more shapes are shared this way.
    fn with(&self, key: &Rc<str>) -> Option<Rc<Shape>> {
        let mut next = self.next.borrow_mut();
        if let Some((k, s)) = next.list.get(next.last as usize) {
            if Rc::ptr_eq(k, key) {
                return Some(s.clone());
            }
        }
        let found = match &next.map {
            Some(map) => map.get(KeyText::of(key)).cloned(),
            None => {
                let at = next
                    .list
                    .iter()
                    .position(|(k, _)| Rc::ptr_eq(k, key))
                    .or_else(|| next.list.iter().position(|(k, _)| same(k, key)));
                at.map(|i| {
                    next.last = i as u32;
                    next.list[i].1.clone()
                })
            }
        };
        if let Some(s) = found {
            return Some(s);
        }
        let count = next.map.as_ref().map_or(next.list.len(), |m| m.len());
        if self.len >= SHARED_KEYS || count >= SHARED_NEXT || SHARED.with(|n| n.get()) >= SHARED_MAX {
            return None;
        }
        SHARED.with(|n| n.set(n.get() + 1));
        // The list goes on where this shape ends it and has room; otherwise the new shape starts a list of its own,
        // with room to grow (twice what it holds, at most what a shared shape may hold).
        let chain = if self.chain.len.get() == self.len && self.len < self.chain.keys.len() {
            self.chain.clone()
        } else {
            let chain = Rc::new(Chain::new(((self.len + 1) * 2).clamp(4, SHARED_KEYS)));
            for k in self.keys() {
                chain.push(k.clone());
            }
            chain
        };
        chain.push(key.clone());
        let s = Rc::new(Shape {
            chain,
            len: self.len + 1,
            next: RefCell::new(Next::default()),
        });
        match &mut next.map {
            Some(map) => {
                map.insert(Key(key.clone()), s.clone());
            }
            None => {
                next.list.reserve_exact(1);
                next.list.push((key.clone(), s.clone()));
                next.last = (next.list.len() - 1) as u32;
                if next.list.len() > SMALL {
                    let list = std::mem::take(&mut next.list);
                    next.map = Some(Box::new(list.into_iter().map(|(k, s)| (Key(k), s)).collect()));
                    next.last = u32::MAX;
                }
            }
        }
        Some(s)
    }
}

/// The shared shape of an object given `keys`, distinct, in this order; `None` when no more shapes are shared.
pub fn shape_of(keys: &[Rc<str>]) -> Option<Rc<Shape>> {
    let mut shape = EMPTY.with(Rc::clone);
    for k in keys {
        shape = shape.with(k)?;
    }
    Some(shape)
}

/// The longest key text [`intern`] shares, and how many texts it keeps at most: property names are short, and a
/// long-lived world must not grow the table without bound when a program makes keys out of data.
const INTERN_LEN: usize = 40;
const INTERN_MAX: usize = 1 << 16;

thread_local! {
    static KEYS: RefCell<HashSet<Rc<str>, RandomState>> = RefCell::new(HashSet::default());
}

/// One shared string per key text: the property names a program writes (literals, patterns, class members) and
/// the keys it stores. An object's key and the key a read asks for are then the same memory, and [`Props`] finds
/// it by comparing pointers instead of text.
pub fn intern(s: &str) -> Rc<str> {
    if s.len() > INTERN_LEN {
        return Rc::from(s);
    }
    KEYS.with(|k| {
        let mut keys = k.borrow_mut();
        if let Some(found) = keys.get(s) {
            return found.clone();
        }
        let key: Rc<str> = Rc::from(s);
        if keys.len() < INTERN_MAX {
            keys.insert(key.clone());
        }
        key
    })
}

#[inline(always)]
fn same(k: &Rc<str>, key: &str) -> bool {
    // A key read through the string the object stores (interned literal keys, `Object.keys`) is the same memory:
    // no need to compare the text.
    k.len() == key.len() && (std::ptr::eq(k.as_ptr(), key.as_ptr()) || same_text(k.as_bytes(), key.as_bytes()))
}

/// Two texts of the same length compared in place: property names are short, and a call to `memcmp` costs more
/// than comparing them eight bytes at a time.
#[inline(always)]
fn same_text(a: &[u8], b: &[u8]) -> bool {
    if a.first() != b.first() {
        return false;
    }
    let n = a.len();
    if n > 32 {
        return a == b;
    }
    let mut i = 0;
    while i + 8 <= n {
        if u64::from_ne_bytes(a[i..i + 8].try_into().unwrap()) != u64::from_ne_bytes(b[i..i + 8].try_into().unwrap()) {
            return false;
        }
        i += 8;
    }
    a[i..].iter().zip(&b[i..]).all(|(x, y)| x == y)
}

/// An object's own properties.
#[derive(Clone)]
pub enum Props {
    /// Keys from a shared shape (`None` for no keys yet), values in its order.
    Shaped(Option<Rc<Shape>>, Vec<Slot>),
    /// Keys of this object's own, each beside its value; the index past [`SMALL`] keys.
    // Boxed so an object without an index (nearly all of them) carries one pointer, not a whole map.
    #[allow(clippy::box_collection)]
    Own(Vec<(Rc<str>, Slot)>, Option<Box<Index>>),
}

impl Default for Props {
    fn default() -> Props {
        Props::Shaped(None, Vec::new())
    }
}

/// What [`Props::shape_ptr`] answers for keys of an object's own: no shape is at that address.
const OWN: *const Shape = std::ptr::dangling();

pub enum Iter<'a> {
    Shaped(std::iter::Zip<std::slice::Iter<'a, Rc<str>>, std::slice::Iter<'a, Slot>>),
    Own(std::slice::Iter<'a, (Rc<str>, Slot)>),
}

impl<'a> Iterator for Iter<'a> {
    type Item = (&'a Rc<str>, &'a Slot);
    #[inline]
    fn next(&mut self) -> Option<Self::Item> {
        match self {
            Iter::Shaped(it) => it.next(),
            Iter::Own(it) => it.next().map(|(k, v)| (k, v)),
        }
    }
}

fn index_of_entries(entries: &[(Rc<str>, Slot)]) -> Option<Box<Index>> {
    (entries.len() > SMALL).then(|| Box::new(index_of(entries.iter().map(|(k, _)| k), entries.len())))
}

impl Props {
    /// No keys yet, with room for `n` values.
    pub fn with_capacity(n: usize) -> Props {
        Props::Shaped(None, Vec::with_capacity(n))
    }

    /// A copy with room for `n` more properties.
    pub fn clone_with_room(&self, n: usize) -> Props {
        match self {
            Props::Shaped(s, values) => {
                let mut copy = Vec::with_capacity(values.len() + n);
                copy.extend(values.iter().cloned());
                Props::Shaped(s.clone(), copy)
            }
            Props::Own(entries, index) => {
                let mut copy = Vec::with_capacity(entries.len() + n);
                copy.extend(entries.iter().cloned());
                Props::Own(copy, index.clone())
            }
        }
    }

    /// Values for the keys of `shape`, in its order.
    pub fn with_shape(shape: Rc<Shape>, values: Vec<Slot>) -> Props {
        debug_assert_eq!(shape.len, values.len());
        Props::Shaped(Some(shape), values)
    }

    /// The shared shape, when the object has one and keys.
    #[inline]
    pub fn shape(&self) -> Option<&Rc<Shape>> {
        match self {
            Props::Shaped(s, _) => s.as_ref(),
            Props::Own(..) => None,
        }
    }

    /// What a cache in the code compares: the shape's address, null for no keys, and an address no shape has for
    /// keys of the object's own.
    #[inline]
    pub fn shape_ptr(&self) -> *const Shape {
        match self {
            Props::Shaped(s, _) => s.as_ref().map_or(std::ptr::null(), Rc::as_ptr),
            Props::Own(..) => OWN,
        }
    }

    /// The value at position `i` of a shaped object.
    #[inline]
    pub fn at(&self, i: usize) -> Option<&Slot> {
        match self {
            Props::Shaped(_, values) => values.get(i),
            Props::Own(..) => None,
        }
    }

    #[inline]
    pub fn find(&self, key: &str) -> Option<usize> {
        match self {
            Props::Shaped(s, _) => s.as_deref()?.find(key),
            Props::Own(entries, index) => match index {
                Some(index) => lookup(index, key),
                None => entries.iter().position(|(k, _)| same(k, key)),
            },
        }
    }

    /// The value at position `i`, as [`Props::find`] gave it.
    #[inline]
    pub fn slot(&self, i: usize) -> &Slot {
        match self {
            Props::Shaped(_, values) => &values[i],
            Props::Own(entries, _) => &entries[i].1,
        }
    }

    #[inline]
    fn slot_mut(&mut self, i: usize) -> &mut Slot {
        match self {
            Props::Shaped(_, values) => &mut values[i],
            Props::Own(entries, _) => &mut entries[i].1,
        }
    }

    /// Adds a key the object does not have.
    fn add(&mut self, key: Rc<str>, value: Slot) {
        if let Props::Shaped(shape, values) = self {
            let next = match shape {
                None => EMPTY.with(|e| e.with(&key)),
                Some(s) => s.with(&key),
            };
            if let Some(next) = next {
                *shape = Some(next);
                values.push(value);
                return;
            }
            self.make_own();
        }
        let Props::Own(entries, index) = self else {
            unreachable!("made own above")
        };
        let at = entries.len();
        entries.push((key, value));
        match index {
            Some(index) => {
                index.insert(Key(entries[at].0.clone()), at as u32);
            }
            None => *index = index_of_entries(entries),
        }
    }

    /// Gives the object keys of its own, in the same order.
    fn make_own(&mut self) {
        let Props::Shaped(shape, values) = self else { return };
        let keys = shape.as_deref().map_or(&[][..], Shape::keys);
        let mut entries = Vec::with_capacity(values.len() + 1);
        entries.extend(keys.iter().cloned().zip(std::mem::take(values)));
        let index = index_of_entries(&entries);
        *self = Props::Own(entries, index);
    }

    #[inline]
    pub fn get(&self, key: &str) -> Option<&Slot> {
        self.find(key).map(|i| self.slot(i))
    }

    #[inline]
    pub fn get_mut(&mut self, key: &str) -> Option<&mut Slot> {
        self.find(key).map(move |i| self.slot_mut(i))
    }

    #[inline]
    pub fn contains_key(&self, key: &str) -> bool {
        self.find(key).is_some()
    }

    /// Sets `key`, keeping its place if it is already there; returns what it held.
    pub fn insert(&mut self, key: Rc<str>, value: Slot) -> Option<Slot> {
        if let Some(i) = self.find(&key) {
            return Some(std::mem::replace(self.slot_mut(i), value));
        }
        self.add(key, value);
        None
    }

    /// Adds `key`, which the caller knows the object does not have yet (the distinct keys of an object literal).
    pub fn push_new(&mut self, key: Rc<str>, value: Slot) {
        self.add(key, value);
    }

    /// Removes `key`; the keys after it keep their order. The object keeps keys of its own from then on.
    pub fn shift_remove(&mut self, key: &str) -> Option<Slot> {
        let i = self.find(key)?;
        self.make_own();
        let Props::Own(entries, index) = self else {
            unreachable!("made own above")
        };
        let (removed, slot) = entries.remove(i);
        if let Some(map) = index {
            if entries.len() > SMALL {
                // The keys after it move up one place.
                map.remove(KeyText::of(&removed));
                for (k, _) in &entries[i..] {
                    if let Some(at) = map.get_mut(KeyText::of(k)) {
                        *at -= 1;
                    }
                }
            } else {
                *index = None;
            }
        }
        Some(slot)
    }

    pub fn reserve(&mut self, n: usize) {
        match self {
            Props::Shaped(_, values) => values.reserve(n),
            Props::Own(entries, _) => entries.reserve(n),
        }
    }

    pub fn extend(&mut self, items: impl IntoIterator<Item = (Rc<str>, Slot)>) {
        for (k, v) in items {
            self.insert(k, v);
        }
    }

    pub fn iter(&self) -> Iter<'_> {
        match self {
            Props::Shaped(s, values) => {
                Iter::Shaped(s.as_deref().map_or(&[][..], Shape::keys).iter().zip(values.iter()))
            }
            Props::Own(entries, _) => Iter::Own(entries.iter()),
        }
    }

    pub fn keys(&self) -> impl Iterator<Item = &Rc<str>> {
        self.iter().map(|(k, _)| k)
    }

    pub fn values(&self) -> impl Iterator<Item = &Slot> {
        self.iter().map(|(_, v)| v)
    }

    pub fn len(&self) -> usize {
        match self {
            Props::Shaped(_, values) => values.len(),
            Props::Own(entries, _) => entries.len(),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}
