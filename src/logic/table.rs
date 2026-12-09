//! What a `Map` or a `Set` holds: its entries in insertion order, found by key in constant time.
//!
//! Keys compare as SameValueZero: a number by value with `-0` the same as `0` and NaN the same as NaN, a string
//! by its text, a BigInt by its value and any other object by identity.
//!
//! Entries live in one list in the order they were added. Removing one leaves a hole (a tombstone) instead of
//! moving the entries after it, so a position stays the same entry while the table is used: an iterator can hold a
//! position and see what is added after it, as the language asks. Holes are squeezed out only once they outnumber
//! the entries; each time that happens (and on `clear`) [`Table::epoch`] moves on, and [`Table::rebase`] turns a
//! position taken before it into the position of the same place after it.
//!
//! Up to [`SMALL`] entries a lookup compares keys from the front, with no index; past it a hash index from key to
//! position is kept.

use super::sealed::Shared;
use crate::logic::jstr::Str;
use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::rc::Rc;

use foldhash::fast::RandomState;

use super::bigint::BigInt;
use super::value::{Kind, V};

/// Up to this many entries a table is searched without an index.
const SMALL: usize = 8;

/// A key as the index holds it: what SameValueZero compares, made hashable.
#[derive(Clone, PartialEq, Eq)]
pub enum Key {
    Undef,
    Null,
    Bool(bool),
    /// The bits of the number, with `-0` made `0` and every NaN made one NaN.
    Num(u64),
    Str(Str),
    Big(Rc<BigInt>),
    /// A string with a lone surrogate, by its code units.
    Wtf(Rc<[u16]>),
    /// A symbol, by its identity key: a symbol read back from a property key is another object for the same symbol.
    Sym(Str),
    /// Any other object, by address: the table holds the object, so the address is not reused while it is a key.
    Obj(usize),
}

impl Hash for Key {
    fn hash<H: Hasher>(&self, h: &mut H) {
        match self {
            Key::Undef => h.write_u8(0),
            Key::Null => h.write_u8(1),
            Key::Bool(b) => h.write_u8(2 + *b as u8),
            Key::Num(n) => h.write_u64(*n),
            Key::Str(s) => s.hash(h),
            Key::Big(b) => b.hash(h),
            Key::Wtf(u) => {
                h.write_u8(5);
                u.hash(h)
            }
            Key::Sym(s) => {
                h.write_u8(4);
                s.hash(h)
            }
            Key::Obj(p) => h.write_usize(*p),
        }
    }
}

#[inline]
fn num_bits(x: f64) -> u64 {
    if x == 0.0 {
        0
    } else if x.is_nan() {
        f64::NAN.to_bits()
    } else {
        x.to_bits()
    }
}

impl Key {
    /// The key `v` is in a table.
    pub fn of(v: &V) -> Key {
        match v {
            V::Undef => Key::Undef,
            V::Null => Key::Null,
            V::Bool(b) => Key::Bool(*b),
            V::Num(x) => Key::Num(num_bits(*x)),
            V::Str(s) => Key::Str(s.clone()),
            V::Obj(o) => {
                // A BigInt is never borrowed to change it; an object that is borrowed so is not a BigInt.
                if let Ok(d) = o.0.try_borrow() {
                    match &d.kind {
                        Kind::BigInt(b) => return Key::Big(b.clone()),
                        Kind::Wtf(u) => return Key::Wtf(u.clone()),
                        Kind::Symbol(s) => return Key::Sym(s.clone()),
                        _ => {}
                    }
                }
                Key::Obj(Shared::as_ptr(&o.0) as *const u8 as usize)
            }
        }
    }

    /// Whether `v`, a key already in a table, is this key.
    #[inline]
    fn is(&self, v: &V) -> bool {
        match (self, v) {
            (Key::Undef, V::Undef) | (Key::Null, V::Null) => true,
            (Key::Bool(a), V::Bool(b)) => a == b,
            (Key::Num(a), V::Num(b)) => *a == num_bits(*b),
            (Key::Str(a), V::Str(b)) => Str::ptr_eq(a, b) || **a == **b,
            (Key::Wtf(a), V::Obj(o)) => {
                matches!(o.0.try_borrow().as_deref(), Ok(d) if matches!(&d.kind, Kind::Wtf(b) if b == a))
            }
            (Key::Obj(p), V::Obj(o)) => *p == Shared::as_ptr(&o.0) as *const u8 as usize,
            (Key::Sym(a), V::Obj(o)) => {
                matches!(o.0.try_borrow().as_deref(), Ok(d) if matches!(&d.kind, Kind::Symbol(b) if **b == **a))
            }
            (Key::Big(a), V::Obj(o)) => {
                matches!(o.0.try_borrow().as_deref(), Ok(d) if matches!(&d.kind, Kind::BigInt(b) if b == a))
            }
            _ => false,
        }
    }
}

/// An entry of a table: a `Set`'s value or a `Map`'s key and value.
pub trait Entry: Clone {
    fn key(&self) -> &V;
    /// The entry as it is added: a key of `-0` is kept as `+0`.
    fn added(self) -> Self;
    /// What setting an entry whose key is already there changes: a `Map`'s value; a `Set` keeps what it has.
    fn update(self, there: &mut Self);
}

#[inline]
fn plus_zero(v: V) -> V {
    match v {
        V::Num(x) if x == 0.0 && x.is_sign_negative() => V::Num(0.0),
        v => v,
    }
}

impl Entry for V {
    #[inline]
    fn key(&self) -> &V {
        self
    }
    fn added(self) -> Self {
        plus_zero(self)
    }
    fn update(self, _: &mut Self) {}
}

impl Entry for (V, V) {
    #[inline]
    fn key(&self) -> &V {
        &self.0
    }
    fn added(self) -> Self {
        (plus_zero(self.0), self.1)
    }
    fn update(self, there: &mut Self) {
        there.1 = self.1;
    }
}

pub struct Table<T> {
    /// The entries in the order they were added; `None` where one was removed.
    slots: Vec<Option<T>>,
    live: usize,
    index: Option<HashMap<Key, u32, RandomState>>,
    epoch: u32,
    /// The last few moves, oldest first: the epoch each one ended, and for each position before it the position of
    /// the same place after it (empty for a `clear`, which sends every place to the start).
    moved: Vec<(u32, Box<[u32]>)>,
}

/// How many moves [`Table::rebase`] can follow back.
const MOVES_KEPT: usize = 8;

impl<T: Entry> Default for Table<T> {
    fn default() -> Self {
        Table::new()
    }
}

impl<T: Entry> Table<T> {
    pub fn new() -> Table<T> {
        Table {
            slots: Vec::new(),
            live: 0,
            index: None,
            epoch: 0,
            moved: Vec::new(),
        }
    }

    /// The entries of `items` in order, a later entry with a key already there replacing its value in place.
    pub fn from_entries(items: impl IntoIterator<Item = T>) -> Table<T> {
        let mut t = Table::new();
        for item in items {
            t.set(item);
        }
        t
    }

    #[inline]
    pub fn len(&self) -> usize {
        self.live
    }

    #[inline]
    pub fn is_empty(&self) -> bool {
        self.live == 0
    }

    /// The entries, in order.
    pub fn iter(&self) -> impl Iterator<Item = &T> {
        self.slots.iter().flatten()
    }

    /// The entries, in order, as a list of their own.
    pub fn to_vec(&self) -> Vec<T> {
        let mut out = Vec::with_capacity(self.live);
        out.extend(self.iter().cloned());
        out
    }

    /// The position of the entry with this key.
    pub fn find(&self, key: &Key) -> Option<usize> {
        match &self.index {
            Some(index) => index.get(key).map(|&i| i as usize),
            None => self
                .slots
                .iter()
                .position(|s| s.as_ref().is_some_and(|e| key.is(e.key()))),
        }
    }

    pub fn get(&self, key: &Key) -> Option<&T> {
        self.find(key).and_then(|i| self.slots[i].as_ref())
    }

    pub fn has(&self, key: &Key) -> bool {
        self.find(key).is_some()
    }

    /// Adds `entry`, or updates the entry with its key in place (see [`Entry::update`]).
    pub fn set(&mut self, entry: T) {
        let key = Key::of(entry.key());
        self.set_keyed(key, entry);
    }

    /// As [`Table::set`], with the key worked out by the caller (before the table was borrowed, since a key may be
    /// the very object that holds the table).
    pub fn set_keyed(&mut self, key: Key, entry: T) {
        if let Some(i) = self.find(&key) {
            if let Some(there) = &mut self.slots[i] {
                entry.update(there);
            }
            return;
        }
        let at = self.slots.len();
        self.slots.push(Some(entry.added()));
        self.live += 1;
        match &mut self.index {
            Some(index) => {
                index.insert(key, at as u32);
            }
            None if self.live > SMALL => self.reindex(),
            None => {}
        }
    }

    /// Removes the entry with this key; whether there was one.
    pub fn remove(&mut self, key: &Key) -> bool {
        let Some(i) = self.find(key) else { return false };
        self.slots[i] = None;
        self.live -= 1;
        if let Some(index) = &mut self.index {
            index.remove(key);
        }
        let dead = self.slots.len() - self.live;
        if dead > SMALL && dead > self.live {
            self.squeeze();
        }
        true
    }

    pub fn clear(&mut self) {
        self.slots.clear();
        self.live = 0;
        self.index = None;
        self.record_move(Box::new([]));
    }

    /// Keeps the entries `keep` says yes to, in order; `keep` is asked once per entry.
    pub fn retain(&mut self, mut keep: impl FnMut(&T) -> bool) {
        let mut changed = false;
        for slot in &mut self.slots {
            if slot.as_ref().is_some_and(|e| !keep(e)) {
                *slot = None;
                self.live -= 1;
                changed = true;
            }
        }
        if changed {
            self.squeeze();
        }
    }

    /// What changes each time positions move: on `clear` and when the holes are squeezed out.
    pub fn epoch(&self) -> u32 {
        self.epoch
    }

    /// The raw list of places, holes included: what an iterator walks with a position of its own.
    pub fn slots(&self) -> &[Option<T>] {
        &self.slots
    }

    /// The position, now, of place `pos` taken at `epoch`: the same place when nothing moved since, the place
    /// the entries before it moved to when holes were squeezed out, and the start after a `clear`. An iterator
    /// rebases each time it is resumed; one left behind more than [`MOVES_KEPT`] moves goes to the end.
    pub fn rebase(&self, epoch: u32, mut pos: usize) -> usize {
        if epoch == self.epoch {
            return pos;
        }
        let behind = self.epoch.wrapping_sub(epoch) as usize;
        if behind > self.moved.len() {
            return self.slots.len();
        }
        for (_, map) in &self.moved[self.moved.len() - behind..] {
            pos = map.get(pos).map_or(0, |&p| p as usize);
        }
        pos
    }

    fn record_move(&mut self, map: Box<[u32]>) {
        self.epoch = self.epoch.wrapping_add(1);
        if self.moved.len() == MOVES_KEPT {
            self.moved.remove(0);
        }
        self.moved.push((self.epoch, map));
    }

    /// Takes out the holes, keeping the order, and records where each place went.
    fn squeeze(&mut self) {
        let mut moved = Vec::with_capacity(self.slots.len() + 1);
        let mut kept = 0u32;
        for s in &self.slots {
            moved.push(kept);
            kept += s.is_some() as u32;
        }
        moved.push(kept);
        self.slots.retain(Option::is_some);
        self.record_move(moved.into_boxed_slice());
        self.index = None;
        if self.live > SMALL {
            self.reindex();
        }
    }

    fn reindex(&mut self) {
        let mut index = HashMap::with_capacity_and_hasher(self.live * 2, RandomState::default());
        for (i, s) in self.slots.iter().enumerate() {
            if let Some(e) = s {
                index.insert(Key::of(e.key()), i as u32);
            }
        }
        self.index = Some(index);
    }
}

impl<T: Entry> Clone for Table<T> {
    fn clone(&self) -> Self {
        Table::from_entries(self.iter().cloned())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn num(x: f64) -> V {
        V::Num(x)
    }

    #[test]
    fn same_value_zero_and_order() {
        let mut t: Table<V> = Table::new();
        for v in [
            num(0.0),
            num(-0.0),
            num(f64::NAN),
            num(f64::NAN),
            V::Str("a".into()),
            V::Str("a".into()),
        ] {
            let k = Key::of(&v);
            t.set_keyed(k, v);
        }
        assert_eq!(t.len(), 3);
        assert!(t.has(&Key::of(&num(-0.0))));
        assert!(t.has(&Key::of(&num(f64::NAN))));
        assert!(!t.has(&Key::of(&num(1.0))));
    }

    #[test]
    fn indexed_past_small_and_squeezed() {
        let mut t: Table<(V, V)> = Table::new();
        for i in 0..40 {
            t.set((num(i as f64), num(i as f64 * 2.0)));
        }
        assert!(t.index.is_some());
        assert_eq!(t.get(&Key::of(&num(17.0))).map(|e| e.1.num()), Some(34.0));
        let e0 = t.epoch();
        for i in 0..30 {
            assert!(t.remove(&Key::of(&num(i as f64))));
        }
        assert_eq!(t.len(), 10);
        assert_ne!(t.epoch(), e0);
        // A cursor taken at entry 35 before the removals is at entry 35 again, through every squeeze since.
        let at = t.rebase(e0, 35);
        assert!(matches!(&t.slots()[at], Some((V::Num(k), _)) if *k == 35.0));
        // One taken at an entry since removed goes to the next one left.
        let at = t.rebase(e0, 12);
        let next = t.slots()[at..].iter().flatten().next();
        assert!(matches!(next, Some((V::Num(k), _)) if *k == 30.0));
        let keys: Vec<f64> = t.iter().map(|e| e.0.num()).collect();
        assert_eq!(keys, (30..40).map(|i| i as f64).collect::<Vec<_>>());
        t.set((num(30.0), num(-1.0)));
        assert_eq!(t.iter().next().map(|e| e.1.num()), Some(-1.0));
    }
}
