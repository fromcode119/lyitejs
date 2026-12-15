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
//! Every key is kept with its hash ([`Str::hash32`]), which a string works out once and then carries. A lookup
//! compares hashes before it compares any text, and a shape keeps a summary of its keys' hashes ([`Shape::bloom`]),
//! so most lookups of a key the object does not have (`key in pseudos`, a read that goes on to the prototype)
//! are answered by one test. Past [`SMALL`] keys a table from hash to position is added, so a large object (a
//! dictionary of translations) is still read in constant time.

use super::sealed::Shared;
use std::cell::{Cell, RefCell, UnsafeCell};
use std::collections::HashMap;
use std::mem::MaybeUninit;

use super::jstr::{text_hash, KeptHash, Str};
use super::value::Slot;

/// Up to this many keys an object is searched without an index.
const SMALL: usize = 16;

/// Up to this many keys of its own an object is searched without an index: past a few, a probe of the index costs
/// less than a scan.
const SMALL_OWN: usize = 8;

/// A key longer than this whose hash is not known yet is looked for without working the hash out, where it can.
const LONG_KEY: usize = 48;

/// Shapes with more keys than this are not shared: an object that large is a dictionary, built from data.
const SHARED_KEYS: usize = 32;
/// The most shapes one shape leads to by adding a key; past it, an object that adds another key gets keys of its
/// own. Keys made from data (`o[id] = ...`) would otherwise grow the shared shapes without bound.
const SHARED_NEXT: usize = 256;
/// The same for the shape of an object with no keys yet: the first keys of the objects a program makes are many
/// (every style property, every attribute), and past the limit each such object would keep keys of its own.
const SHARED_ROOT: usize = 4096;
/// The most shared shapes a thread makes, for the same reason.
const SHARED_MAX: usize = 1 << 15;

/// A key a lookup asks for: its text and its hash. A [`Str`] gives the hash it keeps; a `&str` has it worked out.
pub trait KeyRef {
    fn text(&self) -> &str;
    fn hash32(&self) -> u32;
    /// The hash when it is already known, without working it out.
    #[inline]
    fn known_hash(&self) -> Option<u32> {
        None
    }
}

impl KeyRef for str {
    #[inline]
    fn text(&self) -> &str {
        self
    }
    #[inline]
    fn hash32(&self) -> u32 {
        text_hash(self)
    }
}

impl KeyRef for Str {
    #[inline]
    fn text(&self) -> &str {
        self.as_str()
    }
    #[inline]
    fn hash32(&self) -> u32 {
        Str::hash32(self)
    }
    #[inline]
    fn known_hash(&self) -> Option<u32> {
        self.kept_hash()
    }
}

impl KeyRef for String {
    #[inline]
    fn text(&self) -> &str {
        self.as_str()
    }
    #[inline]
    fn hash32(&self) -> u32 {
        text_hash(self)
    }
}

impl<K: KeyRef + ?Sized> KeyRef for &K {
    #[inline]
    fn text(&self) -> &str {
        (**self).text()
    }
    #[inline]
    fn hash32(&self) -> u32 {
        (**self).hash32()
    }
    #[inline]
    fn known_hash(&self) -> Option<u32> {
        (**self).known_hash()
    }
}

/// A key a lookup carries through several objects (a prototype chain): its text, and its hash once worked out, so
/// the hash of a `&str` is worked out at most once for all of them, and only if an object is searched at all.
pub struct Hashed<'a> {
    pub text: &'a str,
    /// The string the text is, when the caller holds one: its kept hash is used, and kept there once worked out.
    owner: Option<&'a Str>,
    hash: Cell<u32>,
}

impl<'a> Hashed<'a> {
    /// The string held, when the key came as one.
    #[inline]
    pub fn owner(&self) -> Option<&'a Str> {
        self.owner
    }

    /// The key as a string to store: the one held, interned when it can be.
    pub fn to_key(&self) -> Str {
        match self.owner {
            Some(s) => intern_str(s),
            None => intern_hashed(self.text, self.hash32()),
        }
    }
}

impl<'a> From<&'a str> for Hashed<'a> {
    #[inline]
    fn from(text: &'a str) -> Hashed<'a> {
        Hashed {
            text,
            owner: None,
            hash: Cell::new(0),
        }
    }
}
impl<'a> From<&'a Str> for Hashed<'a> {
    #[inline]
    fn from(s: &'a Str) -> Hashed<'a> {
        Hashed {
            text: s.as_str(),
            owner: Some(s),
            hash: Cell::new(0),
        }
    }
}
impl<'a> From<&&'a str> for Hashed<'a> {
    #[inline]
    fn from(text: &&'a str) -> Hashed<'a> {
        Hashed::from(*text)
    }
}
impl<'a> From<&'a String> for Hashed<'a> {
    #[inline]
    fn from(s: &'a String) -> Hashed<'a> {
        Hashed::from(s.as_str())
    }
}
impl<'a, 'b> From<&'b Hashed<'a>> for Hashed<'a> {
    #[inline]
    fn from(h: &'b Hashed<'a>) -> Hashed<'a> {
        Hashed {
            text: h.text,
            owner: h.owner,
            hash: Cell::new(h.hash.get()),
        }
    }
}

impl KeyRef for Hashed<'_> {
    #[inline]
    fn text(&self) -> &str {
        self.text
    }
    #[inline]
    fn hash32(&self) -> u32 {
        let h = self.hash.get();
        if h != 0 {
            return h;
        }
        let h = match self.owner {
            Some(s) => s.hash32(),
            None => text_hash(self.text),
        };
        self.hash.set(h);
        h
    }
    #[inline]
    fn known_hash(&self) -> Option<u32> {
        match self.hash.get() {
            0 => self.owner.and_then(Str::kept_hash),
            h => Some(h),
        }
    }
}

/// The bit a key's hash sets in a [`Shape::bloom`].
#[inline(always)]
fn bit(h: u32) -> u64 {
    1u64 << (h >> 26)
}

/// Whether stored key `k` is `key`: the same memory, or the same text.
#[inline(always)]
fn same(k: &Str, key: &str) -> bool {
    // A key read through the string the object stores (interned literal keys, `Object.keys`) is the same memory:
    // no need to compare the text.
    std::ptr::eq(k.as_str().as_ptr(), key.as_ptr()) && k.len() == key.len() || k.as_str() == key
}

/// From hash to position, for a list of more than [`SMALL`] keys: open addressing, each slot holding a hash and
/// the position after it, so a probe compares hashes without reading the keys.
#[derive(Clone)]
pub struct Index {
    slots: Box<[u64]>,
    len: usize,
}

impl Index {
    fn with_room(n: usize) -> Index {
        Index {
            slots: vec![0; (n * 2).next_power_of_two().max(32)].into_boxed_slice(),
            len: 0,
        }
    }

    /// An index of `hashes`, each at its position.
    fn of(hashes: impl ExactSizeIterator<Item = u32>) -> Index {
        let mut index = Index::with_room(hashes.len());
        for (i, h) in hashes.enumerate() {
            index.put(h, i as u32);
        }
        index
    }

    /// Whether one more key would fill it past half.
    fn full(&self) -> bool {
        (self.len + 1) * 2 > self.slots.len()
    }

    fn put(&mut self, h: u32, at: u32) {
        let mask = self.slots.len() - 1;
        let mut i = h as usize & mask;
        while self.slots[i] != 0 {
            i = (i + 1) & mask;
        }
        self.slots[i] = (h as u64) << 32 | (at as u64 + 1);
        self.len += 1;
    }

    /// The first position with hash `h` that `is` accepts.
    #[inline]
    fn find(&self, h: u32, mut is: impl FnMut(usize) -> bool) -> Option<usize> {
        let mask = self.slots.len() - 1;
        let mut i = h as usize & mask;
        loop {
            let s = self.slots[i];
            if s == 0 {
                return None;
            }
            if (s >> 32) as u32 == h {
                let at = (s as u32 - 1) as usize;
                if is(at) {
                    return Some(at);
                }
            }
            i = (i + 1) & mask;
        }
    }
}

/// The keys objects built the same way share, in order. A shape is never changed: adding a key leads to another
/// shape, kept in `next`, so every object that adds the same keys in the same order ends with the same shape.
///
/// The shapes one object goes through as it gains keys hold the same keys, each one more than the last, so they
/// share one list ([`Chain`]) and each knows how much of it is its own: copied per shape, a chain of thirty keys
/// held thirty lists, the longest ones with an index each.
pub struct Shape {
    chain: Shared<Chain>,
    len: usize,
    /// One bit per key, chosen by its hash: a key whose bit is not set is not among these keys.
    bloom: u64,
    next: RefCell<Next>,
}

/// The keys of a run of shapes, each the one before with a key added. Keys are only ever added at the end, after
/// the last one a shape holds, and never moved, so what a shape reads of the list does not change under it.
struct Chain {
    keys: Box<[UnsafeCell<MaybeUninit<Str>>]>,
    /// The hash of each key, at the same place.
    hashes: Box<[Cell<u32>]>,
    /// How many of `keys` are written.
    len: Cell<usize>,
    /// From hash to place, once the list is longer than [`SMALL`]: a shape finds its own keys among them by their
    /// place, which is before its length.
    // Boxed so a short list (nearly all) carries one pointer, not a whole table.
    index: RefCell<Option<Box<Index>>>,
}

impl Chain {
    fn new(capacity: usize) -> Chain {
        Chain {
            keys: (0..capacity).map(|_| UnsafeCell::new(MaybeUninit::uninit())).collect(),
            hashes: (0..capacity).map(|_| Cell::new(0)).collect(),
            len: Cell::new(0),
            index: RefCell::new(None),
        }
    }

    /// The first `n` keys, which are written.
    #[inline]
    fn keys(&self, n: usize) -> &[Str] {
        debug_assert!(n <= self.len.get());
        // SAFETY: the first `len` entries are written and never written again, `UnsafeCell<MaybeUninit<T>>` has the
        // layout of `T`, and an entry is written only past `len`, through its own cell, never one read here.
        unsafe { std::slice::from_raw_parts(self.keys.as_ptr().cast::<Str>(), n) }
    }

    /// Writes `key` after the last key; the caller knows there is room and that it is not in the list.
    fn push(&self, key: Str) {
        let at = self.len.get();
        let h = key.hash32();
        // SAFETY: entry `at` is past every written one, so nothing reads it; it is written once.
        unsafe { (*self.keys[at].get()).write(key) };
        self.hashes[at].set(h);
        self.len.set(at + 1);
        let mut index = self.index.borrow_mut();
        match &mut *index {
            Some(index) => index.put(h, at as u32),
            None if at + 1 > SMALL => {
                // Room for the whole list, which is as long as a chain gets.
                let mut made = Index::with_room(self.keys.len());
                for (i, h) in self.hashes[..=at].iter().enumerate() {
                    made.put(h.get(), i as u32);
                }
                *index = Some(Box::new(made));
            }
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

/// A key in a map of shapes, hashed by the hash it keeps.
#[derive(Clone)]
#[repr(transparent)]
struct Key(Str);

impl std::hash::Hash for Key {
    #[inline]
    fn hash<H: std::hash::Hasher>(&self, h: &mut H) {
        h.write_u32(self.0.hash32())
    }
}
impl PartialEq for Key {
    #[inline]
    fn eq(&self, other: &Key) -> bool {
        self.0 == other.0
    }
}
impl Eq for Key {}

/// The shapes one shape leads to, by the key added. Most shapes lead to one shape or none, so those are held in
/// place; past one, a list, and a map past [`SMALL`]. In the list the one taken last is checked first, by the key's
/// address: objects made in a loop add the same keys again and again.
///
/// Two variants, not three, so that the one held in place fits in the space of its key and shape: `Rest(None)` is
/// a shape that leads to none.
enum Next {
    One(Str, Shared<Shape>),
    // Boxed: kept in place, every shape would carry what only a shape that leads to several needs.
    Rest(Option<Box<Many>>),
}

impl Default for Next {
    fn default() -> Next {
        Next::Rest(None)
    }
}

struct Many {
    list: Vec<(Str, Shared<Shape>)>,
    // Boxed so a shape that leads to few others (nearly all) carries one pointer, not a whole map.
    #[allow(clippy::box_collection)]
    map: Option<Box<HashMap<Key, Shared<Shape>, KeptHash>>>,
    last: u32,
}

impl Many {
    fn find(&mut self, key: &Str) -> Option<Shared<Shape>> {
        if let Some((k, s)) = self.list.get(self.last as usize) {
            if Str::ptr_eq(k, key) {
                return Some(s.clone());
            }
        }
        match &self.map {
            Some(map) => map.get(&Key(key.clone())).cloned(),
            None => {
                let at = self
                    .list
                    .iter()
                    .position(|(k, _)| Str::ptr_eq(k, key))
                    .or_else(|| self.list.iter().position(|(k, _)| k == key));
                at.map(|i| {
                    self.last = i as u32;
                    self.list[i].1.clone()
                })
            }
        }
    }

    /// [`Many::find`] that writes nothing.
    fn peek(&self, key: &Str) -> Option<Shared<Shape>> {
        match &self.map {
            Some(map) => map.get(&Key(key.clone())).cloned(),
            None => self
                .list
                .iter()
                .find(|(k, _)| Str::ptr_eq(k, key) || k == key)
                .map(|(_, s)| s.clone()),
        }
    }

    fn count(&self) -> usize {
        self.map.as_ref().map_or(self.list.len(), |m| m.len())
    }

    fn add(&mut self, key: &Str, s: &Shared<Shape>) {
        match &mut self.map {
            Some(map) => {
                map.insert(Key(key.clone()), s.clone());
            }
            None => {
                self.list.reserve_exact(1);
                self.list.push((key.clone(), s.clone()));
                self.last = (self.list.len() - 1) as u32;
                if self.list.len() > SMALL {
                    let list = std::mem::take(&mut self.list);
                    self.map = Some(Box::new(list.into_iter().map(|(k, s)| (Key(k), s)).collect()));
                    self.last = u32::MAX;
                }
            }
        }
    }
}

thread_local! {
    /// The shape of an object with no keys, where every shape starts.
    static EMPTY: Shared<Shape> = Shared::new(Shape {
        chain: Shared::new(Chain::new(0)),
        len: 0,
        bloom: 0,
        next: RefCell::new(Next::default()),
    });
    static SHARED: Cell<usize> = const { Cell::new(0) };
}

impl Shape {
    /// The keys, in order.
    #[inline]
    pub fn keys(&self) -> &[Str] {
        self.chain.keys(self.len)
    }

    /// The place of `key`, a long one whose hash is not known: found by comparing lengths first, as working out
    /// the hash of a long text costs more than this.
    fn find_long(&self, key: &str) -> Option<usize> {
        self.keys().iter().position(|k| same(k, key))
    }

    #[inline]
    fn find(&self, key: &str, h: u32) -> Option<usize> {
        if self.bloom & bit(h) == 0 {
            return None;
        }
        if self.len > SMALL {
            // The index holds the whole list; a key past this shape's own is another shape's.
            let keys = self.chain.keys(self.chain.len.get());
            // SAFETY: read without a count, so a shared shape's page is not written; the index is only written while a
            // key is added (`Chain::push`), never while a shape looks a key up.
            return unsafe { self.chain.index.try_borrow_unguarded() }
                .ok()?
                .as_ref()
                .and_then(|index| index.find(h, |i| i < self.len && same(&keys[i], key)));
        }
        let hashes = &self.chain.hashes[..self.len];
        let keys = self.keys();
        (0..self.len).find(|&i| hashes[i].get() == h && same(&keys[i], key))
    }

    /// The shape with `key` added after these keys; `None` when no more shapes are shared this way.
    fn with(&self, key: &Str) -> Option<Shared<Shape>> {
        if crate::alloc::inherited((self as *const Shape).cast()) {
            // A shape of the process this one was made from, on a page the two share: read, never added to.
            // SAFETY: reads only; nothing writes a shape's next shapes but this function, below.
            let next = unsafe { self.next.try_borrow_unguarded() }.ok()?;
            return match next {
                Next::Rest(None) => None,
                Next::One(k, s) => (Str::ptr_eq(k, key) || k == key).then(|| s.clone()),
                Next::Rest(Some(many)) => many.peek(key),
            };
        }
        let mut next = self.next.borrow_mut();
        let found = match &mut *next {
            Next::Rest(None) => None,
            Next::One(k, s) => (Str::ptr_eq(k, key) || k == key).then(|| s.clone()),
            Next::Rest(Some(many)) => many.find(key),
        };
        if let Some(s) = found {
            return Some(s);
        }
        let count = match &*next {
            Next::Rest(None) => 0,
            Next::One(..) => 1,
            Next::Rest(Some(many)) => many.count(),
        };
        if self.len >= SHARED_KEYS
            || count >= if self.len == 0 { SHARED_ROOT } else { SHARED_NEXT }
            || SHARED.with(|n| n.get()) >= SHARED_MAX
        {
            return None;
        }
        SHARED.with(|n| n.set(n.get() + 1));
        // The list goes on where this shape ends it and has room; otherwise the new shape starts a list of its own,
        // with room to grow (twice what it holds, at most what a shared shape may hold).
        let chain = if self.chain.len.get() == self.len && self.len < self.chain.keys.len() {
            self.chain.clone()
        } else {
            let chain = Shared::new(Chain::new(((self.len + 1) * 2).clamp(4, SHARED_KEYS)));
            for k in self.keys() {
                chain.push(k.clone());
            }
            chain
        };
        chain.push(key.clone());
        let s = Shared::new(Shape {
            chain,
            len: self.len + 1,
            bloom: self.bloom | bit(key.hash32()),
            next: RefCell::new(Next::default()),
        });
        match std::mem::take(&mut *next) {
            Next::Rest(None) => *next = Next::One(key.clone(), s.clone()),
            Next::One(k, first) => {
                let mut many = Many {
                    list: Vec::with_capacity(2),
                    map: None,
                    last: u32::MAX,
                };
                many.add(&k, &first);
                many.add(key, &s);
                *next = Next::Rest(Some(Box::new(many)));
            }
            Next::Rest(Some(mut many)) => {
                many.add(key, &s);
                *next = Next::Rest(Some(many));
            }
        }
        Some(s)
    }
}

/// Seals ([`Shared::seal`]) every shape there is, and the lists of keys they read: what is made from them after
/// takes and lets go of them without writing their memory. Returns how many shapes were sealed.
pub fn seal_shapes() -> usize {
    let mut todo = vec![EMPTY.with(Shared::clone)];
    let mut sealed = 0;
    while let Some(s) = todo.pop() {
        if Shared::is_sealed(&s) {
            continue;
        }
        Shared::seal(&s);
        Shared::seal(&s.chain);
        sealed += 1;
        match &*s.next.borrow() {
            Next::Rest(None) => {}
            Next::One(_, n) => todo.push(n.clone()),
            Next::Rest(Some(many)) => match &many.map {
                Some(map) => todo.extend(map.values().cloned()),
                None => todo.extend(many.list.iter().map(|(_, n)| n.clone())),
            },
        }
    }
    sealed
}

/// The shared shape of an object given `keys`, distinct, in this order; `None` when no more shapes are shared.
pub fn shape_of(keys: &[Str]) -> Option<Shared<Shape>> {
    let mut shape = EMPTY.with(Shared::clone);
    for k in keys {
        shape = shape.with(k)?;
    }
    Some(shape)
}

/// The longest key text [`intern`] shares, and how many texts it keeps at most: property names are short, and a
/// long-lived world must not grow the table without bound when a program makes keys out of data.
const INTERN_LEN: usize = 40;
const INTERN_MAX: usize = 1 << 16;

/// The interned strings, found by hash and text: open addressing over the list of strings, each slot holding a
/// hash and the place after it, so a lookup that already knows the hash of its text works out nothing again.
#[derive(Default)]
struct Interned {
    slots: Vec<u64>,
    strs: Vec<Str>,
}

impl Interned {
    fn find(&self, text: &str, h: u32) -> Option<&Str> {
        if self.slots.is_empty() {
            return None;
        }
        let mask = self.slots.len() - 1;
        let mut i = h as usize & mask;
        loop {
            let s = self.slots[i];
            if s == 0 {
                return None;
            }
            if (s >> 32) as u32 == h {
                let k = &self.strs[(s as u32 - 1) as usize];
                if k.as_str() == text {
                    return Some(k);
                }
            }
            i = (i + 1) & mask;
        }
    }

    fn add(&mut self, key: Str, h: u32) {
        if (self.strs.len() + 1) * 4 > self.slots.len() * 3 {
            let mut slots = vec![0u64; (self.slots.len() * 2).max(1024)];
            let mask = slots.len() - 1;
            for (at, k) in self.strs.iter().enumerate() {
                let kh = k.hash32();
                let mut i = kh as usize & mask;
                while slots[i] != 0 {
                    i = (i + 1) & mask;
                }
                slots[i] = (kh as u64) << 32 | (at as u64 + 1);
            }
            self.slots = slots;
        }
        let mask = self.slots.len() - 1;
        let mut i = h as usize & mask;
        while self.slots[i] != 0 {
            i = (i + 1) & mask;
        }
        self.slots[i] = (h as u64) << 32 | (self.strs.len() as u64 + 1);
        self.strs.push(key);
    }
}

thread_local! {
    static KEYS: RefCell<Interned> = RefCell::new(Interned::default());
    /// Keys interned by a process made from another, while `KEYS` is the other's, on pages the two share: added
    /// here, so those pages are only read.
    static MORE: RefCell<Interned> = RefCell::new(Interned::default());
}

/// One shared string per key text: the property names a program writes (literals, patterns, class members) and
/// the keys it stores. An object's key and the key a read asks for are then the same memory, and [`Props`] finds
/// it by comparing pointers instead of text.
pub fn intern(s: &str) -> Str {
    if s.len() > INTERN_LEN {
        return Str::from(s);
    }
    intern_hashed(s, text_hash(s))
}

/// [`intern`] of a text whose hash is known.
fn intern_hashed(s: &str, h: u32) -> Str {
    if s.len() > INTERN_LEN {
        return Str::from(s);
    }
    // SAFETY: the table is only written below, and nothing found in it is held across that.
    let (found, inherited, count) = KEYS.with(|k| match unsafe { k.try_borrow_unguarded() } {
        Ok(keys) => (
            keys.find(s, h).cloned(),
            crate::alloc::inherited(keys.slots.as_ptr().cast()),
            keys.strs.len(),
        ),
        Err(_) => (None, false, 0),
    });
    if let Some(found) = found {
        return found;
    }
    let add = |keys: &mut Interned, count: usize| {
        let _values = crate::alloc::for_values();
        let key = Str::from(s);
        key.keep_hash(h);
        if count + keys.strs.len() < INTERN_MAX {
            key.set_interned();
            // Kept for the life of the process: counting its owners would only write its memory.
            key.seal();
            keys.add(key.clone(), h);
        }
        key
    };
    if inherited {
        return MORE.with(|m| {
            let mut more = m.borrow_mut();
            match more.find(s, h) {
                Some(found) => found.clone(),
                None => add(&mut more, count),
            }
        });
    }
    KEYS.with(|k| add(&mut k.borrow_mut(), 0))
}

/// [`intern`] for a string already held: itself when it is the interned copy.
pub fn intern_str(s: &Str) -> Str {
    if s.is_interned() || s.len() > INTERN_LEN {
        return s.clone();
    }
    intern_hashed(s, s.hash32())
}

/// One own property of an object with keys of its own.
#[derive(Clone)]
pub struct Entry {
    key: Str,
    hash: u32,
    slot: Slot,
}

/// An object's own properties.
#[derive(Clone)]
pub enum Props {
    /// Keys from a shared shape (`None` for no keys yet), values in its order.
    Shaped(Option<Shared<Shape>>, Vec<Slot>),
    /// Keys of this object's own, each beside its value; the bit of each key's hash, as a shape keeps them
    /// ([`Shape::bloom`]); the index past [`SMALL_OWN`] keys.
    // Boxed whole: an object whose keys are its own is rare, and in place they made every object 8 bytes larger.
    Own(Box<OwnKeys>),
}

/// The keys of an object's own ([`Props::Own`]).
#[derive(Clone)]
pub struct OwnKeys {
    entries: Vec<Entry>,
    bloom: u64,
    // Boxed so a list without an index (nearly all of them) carries one pointer, not a whole table.
    index: Option<Box<Index>>,
}

impl Default for Props {
    fn default() -> Props {
        Props::Shaped(None, Vec::new())
    }
}

/// What [`Props::shape_ptr`] answers for keys of an object's own: no shape is at that address.
const OWN: *const Shape = std::ptr::dangling();

pub enum Iter<'a> {
    Shaped(std::iter::Zip<std::slice::Iter<'a, Str>, std::slice::Iter<'a, Slot>>),
    Own(std::slice::Iter<'a, Entry>),
}

impl<'a> Iterator for Iter<'a> {
    type Item = (&'a Str, &'a Slot);
    #[inline]
    fn next(&mut self) -> Option<Self::Item> {
        match self {
            Iter::Shaped(it) => it.next(),
            Iter::Own(it) => it.next().map(|e| (&e.key, &e.slot)),
        }
    }
}

fn index_of_entries(entries: &[Entry]) -> Option<Box<Index>> {
    (entries.len() > SMALL_OWN).then(|| Box::new(Index::of(entries.iter().map(|e| e.hash))))
}

fn bloom_of(entries: &[Entry]) -> u64 {
    entries.iter().fold(0, |b, e| b | bit(e.hash))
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
            Props::Own(own) => {
                let mut entries = Vec::with_capacity(own.entries.len() + n);
                entries.extend(own.entries.iter().cloned());
                Props::Own(Box::new(OwnKeys {
                    entries,
                    bloom: own.bloom,
                    index: own.index.clone(),
                }))
            }
        }
    }

    /// Values for the keys of `shape`, in its order.
    pub fn with_shape(shape: Shared<Shape>, values: Vec<Slot>) -> Props {
        debug_assert_eq!(shape.len, values.len());
        Props::Shaped(Some(shape), values)
    }

    /// The shared shape, when the object has one and keys.
    #[inline]
    pub fn shape(&self) -> Option<&Shared<Shape>> {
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
            Props::Shaped(s, _) => s.as_ref().map_or(std::ptr::null(), Shared::as_ptr),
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

    /// The position of `key`, a `&str` (its hash worked out here) or a [`Str`] (the hash it keeps).
    #[inline]
    pub fn find<K: KeyRef + ?Sized>(&self, key: &K) -> Option<usize> {
        let text = key.text();
        let h = match key.known_hash() {
            Some(h) => h,
            None if text.len() <= LONG_KEY => key.hash32(),
            None => return self.find_long(key),
        };
        self.find_hashed(text, h)
    }

    /// [`Props::find`] for a long key whose hash is not known yet: a list of few keys is searched by comparing
    /// lengths first, so a text that may be read once is not hashed whole.
    #[inline(never)]
    fn find_long<K: KeyRef + ?Sized>(&self, key: &K) -> Option<usize> {
        let text = key.text();
        match self {
            Props::Shaped(None, _) => None,
            Props::Shaped(Some(s), _) if s.len <= SMALL => s.find_long(text),
            Props::Own(own) if own.index.is_none() => own.entries.iter().position(|e| same(&e.key, text)),
            _ => self.find_hashed(text, key.hash32()),
        }
    }

    #[inline]
    fn find_hashed(&self, key: &str, h: u32) -> Option<usize> {
        match self {
            Props::Shaped(s, _) => s.as_deref()?.find(key, h),
            Props::Own(own) => {
                if own.bloom & bit(h) == 0 {
                    return None;
                }
                let entries = &own.entries;
                match &own.index {
                    Some(index) => index.find(h, |i| same(&entries[i].key, key)),
                    None => entries.iter().position(|e| e.hash == h && same(&e.key, key)),
                }
            }
        }
    }

    /// The value at position `i`, as [`Props::find`] gave it.
    #[inline]
    pub fn slot(&self, i: usize) -> &Slot {
        match self {
            Props::Shaped(_, values) => &values[i],
            Props::Own(own) => &own.entries[i].slot,
        }
    }

    #[inline]
    fn slot_mut(&mut self, i: usize) -> &mut Slot {
        match self {
            Props::Shaped(_, values) => &mut values[i],
            Props::Own(own) => &mut own.entries[i].slot,
        }
    }

    /// Adds a key the object does not have.
    fn add(&mut self, key: Str, value: Slot) {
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
        let Props::Own(own) = self else {
            unreachable!("made own above")
        };
        let OwnKeys { entries, bloom, index } = &mut **own;
        let at = entries.len();
        let hash = key.hash32();
        *bloom |= bit(hash);
        entries.push(Entry { key, hash, slot: value });
        match index {
            Some(i) if !i.full() => i.put(hash, at as u32),
            _ => *index = index_of_entries(entries),
        }
    }

    /// Gives the object keys of its own, in the same order.
    fn make_own(&mut self) {
        let Props::Shaped(shape, values) = self else { return };
        let (keys, hashes): (&[Str], &[Cell<u32>]) = match shape.as_deref() {
            Some(s) => (s.keys(), &s.chain.hashes[..s.len]),
            None => (&[], &[]),
        };
        let mut entries = Vec::with_capacity(values.len() + 1);
        entries.extend(
            keys.iter()
                .zip(hashes)
                .zip(std::mem::take(values))
                .map(|((k, h), slot)| Entry {
                    key: k.clone(),
                    hash: h.get(),
                    slot,
                }),
        );
        let index = index_of_entries(&entries);
        let bloom = bloom_of(&entries);
        *self = Props::Own(Box::new(OwnKeys { entries, bloom, index }));
    }

    /// Gives back the room grown for keys that did not come.
    pub fn shrink_to_fit(&mut self) {
        match self {
            Props::Shaped(_, values) => values.shrink_to_fit(),
            Props::Own(own) => own.entries.shrink_to_fit(),
        }
    }

    #[inline]
    pub fn get<K: KeyRef + ?Sized>(&self, key: &K) -> Option<&Slot> {
        self.find(key).map(|i| self.slot(i))
    }

    #[inline]
    pub fn get_mut<K: KeyRef + ?Sized>(&mut self, key: &K) -> Option<&mut Slot> {
        self.find(key).map(move |i| self.slot_mut(i))
    }

    #[inline]
    pub fn contains_key<K: KeyRef + ?Sized>(&self, key: &K) -> bool {
        self.find(key).is_some()
    }

    /// Sets `key`, keeping its place if it is already there; returns what it held.
    pub fn insert(&mut self, key: Str, value: Slot) -> Option<Slot> {
        if let Some(i) = self.find(&key) {
            return Some(std::mem::replace(self.slot_mut(i), value));
        }
        self.add(key, value);
        None
    }

    /// Adds `key`, which the caller knows the object does not have yet (the distinct keys of an object literal).
    pub fn push_new(&mut self, key: Str, value: Slot) {
        self.add(key, value);
    }

    /// Removes `key`; the keys after it keep their order. The object keeps keys of its own from then on.
    pub fn shift_remove<K: KeyRef + ?Sized>(&mut self, key: &K) -> Option<Slot> {
        let i = self.find(key)?;
        self.make_own();
        let Props::Own(own) = self else {
            unreachable!("made own above")
        };
        let OwnKeys { entries, bloom, index } = &mut **own;
        let removed = entries.remove(i);
        *bloom = bloom_of(entries);
        if index.is_some() {
            // The keys after it move up one place.
            *index = index_of_entries(entries);
        }
        Some(removed.slot)
    }

    pub fn reserve(&mut self, n: usize) {
        match self {
            Props::Shaped(_, values) => values.reserve(n),
            Props::Own(own) => own.entries.reserve(n),
        }
    }

    pub fn extend(&mut self, items: impl IntoIterator<Item = (Str, Slot)>) {
        for (k, v) in items {
            self.insert(k, v);
        }
    }

    pub fn iter(&self) -> Iter<'_> {
        match self {
            Props::Shaped(s, values) => {
                Iter::Shaped(s.as_deref().map_or(&[][..], Shape::keys).iter().zip(values.iter()))
            }
            Props::Own(own) => Iter::Own(own.entries.iter()),
        }
    }

    pub fn keys(&self) -> impl Iterator<Item = &Str> {
        self.iter().map(|(k, _)| k)
    }

    pub fn values(&self) -> impl Iterator<Item = &Slot> {
        self.iter().map(|(_, v)| v)
    }

    pub fn len(&self) -> usize {
        match self {
            Props::Shaped(_, values) => values.len(),
            Props::Own(own) => own.entries.len(),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

#[cfg(test)]
mod size {
    #[test]
    fn a_shape_is_small() {
        // Every shape a program's objects go through: one that leads to a single other holds it in place.
        assert!(
            std::mem::size_of::<super::Shape>() <= 48,
            "{}",
            std::mem::size_of::<super::Shape>()
        );
    }
}
