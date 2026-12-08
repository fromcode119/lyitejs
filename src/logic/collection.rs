//! Iterating a `Map` or a `Set` while it changes, as JavaScript does: an entry added during the loop is visited, one
//! deleted before its turn is not, and after `clear()` the loop goes on with what is added next.
//!
//! An iterator is a cursor: the place in insertion order of the next entry to look at. It reads the collection
//! through [`entry_at`], which says for a place whether it is past the end, an entry, or a hole (an entry deleted
//! while its place is kept). The storage decides which places it keeps: one that removes an entry and moves the
//! later ones down tells the cursors through [`Interp::collection_removed`], so each still points at the entry it
//! pointed at; one that keeps a hole in the place of a deleted entry needs no such call until it compacts.

use std::cell::Cell;
use std::rc::{Rc, Weak};

use super::interp::{Interp, R};
use super::value::{Data, Kind, O, V};
use std::cell::RefCell;

/// What a place in a collection's insertion order holds.
pub enum At {
    /// Past the last entry.
    End,
    /// A deleted entry whose place is kept. The storage now moves later entries down instead; one that keeps
    /// places answers this.
    #[allow(dead_code)]
    Hole,
    /// A live entry: its key and value (a set's value is its key).
    Entry(V, V),
}

/// The place `i` of a map's or set's entries.
#[inline]
pub fn entry_at(kind: &Kind, i: usize) -> At {
    match kind {
        Kind::Map(m) => m.get(i).map_or(At::End, |(k, v)| At::Entry(k.clone(), v.clone())),
        Kind::Set(s) => s.get(i).map_or(At::End, |k| At::Entry(k.clone(), k.clone())),
        _ => At::End,
    }
}

/// Which part of each entry an iterator gives.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Part {
    Keys,
    Values,
    Entries,
}

/// An iterator's place in a collection: shared with the list of cursors the interpreter adjusts.
pub struct Cursor {
    pub of: O,
    pub at: Rc<Cell<usize>>,
    pub part: Part,
}

/// A collection and one cursor walking it, both held weakly.
type Watch = (Weak<RefCell<Data>>, Weak<Cell<usize>>);

/// The cursors open on collections, so a removal that moves entries can move them too.
#[derive(Default)]
pub struct Cursors(RefCell<Vec<Watch>>);

impl Interp<'_> {
    /// A cursor at the start of `o`, registered so changes to `o` keep it on its entry.
    pub(crate) fn cursor(&self, o: &O, part: Part) -> Cursor {
        let at = Rc::new(Cell::new(0));
        let mut list = self.cursors.0.borrow_mut();
        // Cursors whose iterator is gone are dropped when the list has doubled since the last time.
        if list.len() >= 16 && list.len().is_power_of_two() {
            list.retain(|(o, c)| o.strong_count() > 0 && c.strong_count() > 0);
        }
        list.push((Rc::downgrade(&o.0), Rc::downgrade(&at)));
        drop(list);
        Cursor {
            of: o.clone(),
            at,
            part,
        }
    }

    /// The next entry from `c`, as the iterator gives it, or `None` past the end.
    pub(crate) fn cursor_step(&self, c: &Cursor) -> Option<V> {
        let (k, v) = self.cursor_entry(c)?;
        Some(match c.part {
            Part::Keys => k,
            Part::Values => v,
            Part::Entries => self.array(vec![k, v]),
        })
    }

    /// The next live entry from `c`, its key and value; the cursor moves past it.
    pub(crate) fn cursor_entry(&self, c: &Cursor) -> Option<(V, V)> {
        loop {
            let i = c.at.get();
            let at = entry_at(&c.of.0.borrow().kind, i);
            match at {
                At::End => return None,
                At::Hole => c.at.set(i + 1),
                At::Entry(k, v) => {
                    c.at.set(i + 1);
                    return Some((k, v));
                }
            }
        }
    }

    /// `o` removed the entry at place `i` and moved the later ones down by one: each cursor past it moves too.
    pub(crate) fn collection_removed(&self, o: &O, i: usize) {
        self.each_cursor(o, |at| {
            if at.get() > i {
                at.set(at.get() - 1);
            }
        });
    }

    /// `o` removed every entry: each cursor on it starts again at what is added next.
    pub(crate) fn collection_cleared(&self, o: &O) {
        self.each_cursor(o, |at| at.set(0));
    }

    fn each_cursor(&self, o: &O, f: impl Fn(&Cell<usize>)) {
        let list = self.cursors.0.borrow();
        if list.is_empty() {
            return;
        }
        let me = Rc::as_ptr(&o.0);
        for (of, at) in list.iter() {
            if of.as_ptr() == me {
                if let Some(at) = at.upgrade() {
                    f(&at);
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
