//! An object's own properties, in the order they were added.
//!
//! Most objects a render makes have a few keys (an element's props, a small literal), so the properties are one
//! list searched from the front: no hashing, and one allocation. Past [`SMALL`] keys a hash index from key to
//! position is added, so a large object (a dictionary of translations) is still read in constant time.

use std::collections::HashMap;
use std::rc::Rc;

use foldhash::fast::RandomState;

use super::value::Slot;

/// Up to this many keys an object is searched without an index.
const SMALL: usize = 8;

#[derive(Clone, Default)]
pub struct Props {
    entries: Vec<(Rc<str>, Slot)>,
    // Boxed so an object without an index (nearly all of them) carries one pointer, not a whole map.
    #[allow(clippy::box_collection)]
    index: Option<Box<HashMap<Rc<str>, u32, RandomState>>>,
}

#[inline]
fn same(k: &Rc<str>, key: &str) -> bool {
    // A key read through the string the object stores (the usual case for literal keys and `Object.keys`)
    // is the same memory: no need to compare the text.
    // Keys that differ mostly differ in their first byte: that check costs less than calling `memcmp`.
    k.len() == key.len()
        && (std::ptr::eq(k.as_ptr(), key.as_ptr()) || (k.as_bytes().first() == key.as_bytes().first() && **k == *key))
}

impl Props {
    #[inline]
    fn find(&self, key: &str) -> Option<usize> {
        match &self.index {
            Some(index) => index.get(key).map(|&i| i as usize),
            None => self.entries.iter().position(|(k, _)| same(k, key)),
        }
    }

    fn build_index(&mut self) {
        let mut index: HashMap<Rc<str>, u32, RandomState> =
            HashMap::with_capacity_and_hasher(self.entries.len() * 2, RandomState::default());
        for (i, (k, _)) in self.entries.iter().enumerate() {
            index.insert(k.clone(), i as u32);
        }
        self.index = Some(Box::new(index));
    }

    #[inline]
    pub fn get(&self, key: &str) -> Option<&Slot> {
        self.find(key).map(|i| &self.entries[i].1)
    }

    #[inline]
    pub fn get_mut(&mut self, key: &str) -> Option<&mut Slot> {
        self.find(key).map(move |i| &mut self.entries[i].1)
    }

    #[inline]
    pub fn contains_key(&self, key: &str) -> bool {
        self.find(key).is_some()
    }

    /// Sets `key`, keeping its place if it is already there; returns what it held.
    pub fn insert(&mut self, key: Rc<str>, value: Slot) -> Option<Slot> {
        if let Some(i) = self.find(&key) {
            return Some(std::mem::replace(&mut self.entries[i].1, value));
        }
        let at = self.entries.len();
        match &mut self.index {
            Some(index) => {
                index.insert(key.clone(), at as u32);
                self.entries.push((key, value));
            }
            None => {
                self.entries.push((key, value));
                if self.entries.len() > SMALL {
                    self.build_index();
                }
            }
        }
        None
    }

    /// Adds `key`, which the caller knows the object does not have yet (the distinct keys of an object literal).
    pub fn push_new(&mut self, key: Rc<str>, value: Slot) {
        let at = self.entries.len();
        if let Some(index) = &mut self.index {
            index.insert(key.clone(), at as u32);
        }
        self.entries.push((key, value));
        if self.index.is_none() && self.entries.len() > SMALL {
            self.build_index();
        }
    }

    /// Removes `key`; the keys after it keep their order.
    pub fn shift_remove(&mut self, key: &str) -> Option<Slot> {
        let i = self.find(key)?;
        let (_, slot) = self.entries.remove(i);
        if self.index.is_some() {
            if self.entries.len() > SMALL {
                self.build_index();
            } else {
                self.index = None;
            }
        }
        Some(slot)
    }

    pub fn reserve(&mut self, n: usize) {
        self.entries.reserve(n);
    }

    pub fn extend(&mut self, items: impl IntoIterator<Item = (Rc<str>, Slot)>) {
        for (k, v) in items {
            self.insert(k, v);
        }
    }

    pub fn iter(&self) -> impl Iterator<Item = (&Rc<str>, &Slot)> {
        self.entries.iter().map(|(k, v)| (k, v))
    }

    pub fn keys(&self) -> impl Iterator<Item = &Rc<str>> {
        self.entries.iter().map(|(k, _)| k)
    }

    pub fn values(&self) -> impl Iterator<Item = &Slot> {
        self.entries.iter().map(|(_, v)| v)
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}
