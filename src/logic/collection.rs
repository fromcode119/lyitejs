//! Iterating a `Map` or a `Set` while it changes, as JavaScript does: an entry added during the loop is visited, one
//! deleted before its turn is not, and after `clear()` the loop goes on with what is added next.
//!
//! An iterator is a cursor: a place in the collection's [`Table`](super::table::Table) and the table's epoch when
//! the place was taken. A deleted entry leaves a hole, so places do not move until the table squeezes its holes
//! out or is cleared; each of those moves the epoch on, and [`Table::rebase`](super::table::Table::rebase) maps a
//! place across it. `delete` and `clear` rebase the cursors open on that collection at once
//! ([`Interp::collection_moved`]), so a cursor never falls further behind than the one move the table can always
//! follow, however many moves happen before it is resumed.

use super::sealed::{SealCell, Shared, SharedWeak};
use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};

use super::interp::{Interp, R};
use super::value::{Data, Kind, O, V};

/// Which part of each entry an iterator gives.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Part {
    Keys,
    Values,
    Entries,
}

/// Where a cursor is: the place of the next entry to look at, and the table's epoch it was taken in.
#[derive(Default)]
pub struct Place {
    at: Cell<usize>,
    epoch: Cell<u32>,
}

/// An iterator's place in a collection: shared with the list of cursors the interpreter rebases.
pub struct Cursor {
    pub of: O,
    pub place: Rc<Place>,
    pub part: Part,
}

/// A collection and one cursor walking it, both held weakly.
type Watch = (SharedWeak<SealCell<Data>>, Weak<Place>);

/// The cursors open on collections, so a move of a table's places can move them too.
#[derive(Default)]
pub struct Cursors(RefCell<Vec<Watch>>);

/// The epoch of a map's or set's table, and the place `pos` taken at `epoch` rebased to now.
fn rebase(kind: &Kind, epoch: u32, pos: usize) -> Option<(u32, usize)> {
    match kind {
        Kind::Map(m) => Some((m.epoch(), m.rebase(epoch, pos))),
        Kind::Set(s) => Some((s.epoch(), s.rebase(epoch, pos))),
        _ => None,
    }
}

/// The first live entry at or after place `i`: its place, key and value.
fn entry_from(kind: &Kind, mut i: usize) -> Option<(usize, V, V)> {
    match kind {
        Kind::Map(m) => {
            let slots = m.slots();
            while i < slots.len() {
                if let Some((k, v)) = &slots[i] {
                    return Some((i, k.clone(), v.clone()));
                }
                i += 1;
            }
            None
        }
        Kind::Set(s) => {
            let slots = s.slots();
            while i < slots.len() {
                if let Some(k) = &slots[i] {
                    return Some((i, k.clone(), k.clone()));
                }
                i += 1;
            }
            None
        }
        _ => None,
    }
}

impl Interp<'_> {
    /// A cursor at the start of `o`, registered so a move of `o`'s places keeps it on its entry.
    pub(crate) fn cursor(&self, o: &O, part: Part) -> Cursor {
        let place = Rc::new(Place::default());
        if let Some((epoch, _)) = rebase(&o.0.borrow().kind, 0, 0) {
            place.epoch.set(epoch);
        }
        let mut list = self.cursors.0.borrow_mut();
        // Cursors whose iterator is gone are dropped when the list has doubled since the last time.
        if list.len() >= 16 && list.len().is_power_of_two() {
            list.retain(|(o, c)| o.strong_count() > 0 && c.strong_count() > 0);
        }
        list.push((Shared::downgrade(&o.0), Rc::downgrade(&place)));
        drop(list);
        Cursor {
            of: o.clone(),
            place,
            part,
        }
    }

    /// The next entry from `c`, as the iterator gives it, or `None` past the end.
    #[inline]
    pub(crate) fn cursor_step(&self, c: &Cursor) -> Option<V> {
        if c.part == Part::Entries {
            let (k, v) = self.cursor_entry(c)?;
            return Some(self.array(vec![k, v]));
        }
        let d = c.of.0.borrow();
        let p = &c.place;
        let (slots_len, found) = match &d.kind {
            Kind::Set(s) => {
                let mut at = s.rebase(p.epoch.get(), p.at.get());
                p.epoch.set(s.epoch());
                let slots = s.slots();
                while at < slots.len() && slots[at].is_none() {
                    at += 1;
                }
                (at, slots.get(at).and_then(|e| e.clone()))
            }
            Kind::Map(m) => {
                let mut at = m.rebase(p.epoch.get(), p.at.get());
                p.epoch.set(m.epoch());
                let slots = m.slots();
                while at < slots.len() && slots[at].is_none() {
                    at += 1;
                }
                let part = c.part;
                (
                    at,
                    slots.get(at).and_then(|e| {
                        e.as_ref()
                            .map(|(k, v)| if part == Part::Keys { k.clone() } else { v.clone() })
                    }),
                )
            }
            _ => return None,
        };
        match found {
            Some(v) => {
                p.at.set(slots_len + 1);
                Some(v)
            }
            None => {
                p.at.set(slots_len);
                None
            }
        }
    }

    /// The next live entry from `c`, its key and value; the cursor moves past it.
    pub(crate) fn cursor_entry(&self, c: &Cursor) -> Option<(V, V)> {
        let d = c.of.0.borrow();
        let p = &c.place;
        let (epoch, at) = rebase(&d.kind, p.epoch.get(), p.at.get())?;
        p.epoch.set(epoch);
        match entry_from(&d.kind, at) {
            Some((i, k, v)) => {
                p.at.set(i + 1);
                Some((k, v))
            }
            None => {
                p.at.set(at);
                None
            }
        }
    }

    /// `o`'s table may have moved its places (a `delete` that squeezed the holes out, a `clear`): each cursor open
    /// on it is rebased now, while the table can still follow the move.
    pub(crate) fn collection_moved(&self, o: &O) {
        let list = self.cursors.0.borrow();
        if list.is_empty() {
            return;
        }
        let d = o.0.borrow();
        let me = Shared::as_ptr(&o.0);
        for (of, place) in list.iter() {
            if of.as_ptr() == me {
                if let Some(p) = place.upgrade() {
                    if let Some((epoch, at)) = rebase(&d.kind, p.epoch.get(), p.at.get()) {
                        p.epoch.set(epoch);
                        p.at.set(at);
                    }
                }
            }
        }
    }

    /// `Map.prototype.forEach` and `Set.prototype.forEach`: `f(value, key, collection)` for each entry, live.
    pub(crate) fn collection_for_each(&self, o: &O, f: &V, this_arg: &V) -> R<()> {
        let c = self.cursor(o, Part::Entries);
        while let Some((k, v)) = self.cursor_entry(&c) {
            self.call(f, this_arg.clone(), vec![v, k, V::Obj(o.clone())])?;
        }
        Ok(())
    }
}
