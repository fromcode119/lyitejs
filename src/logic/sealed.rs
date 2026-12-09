//! Shared ownership that a value can leave.
//!
//! A long-lived world keeps the values its modules made (functions, prototypes, configuration) from one render to
//! the next, and every render takes and lets go of them many times. With a count in the value, each of those is a
//! write to the value's memory, so no page that holds one stays as it was: it could not be shared between
//! processes, nor given back to the system and read again from a file.
//!
//! [`Shared`] counts as `Rc` does, with two 32-bit counts in place of two words. A value can be *sealed*: from then
//! on it is not counted at all, and taking and letting go of it write nothing. A sealed value is never freed; the
//! collector still empties one nothing reaches, so what it held is freed, and only its own few bytes stay. A world
//! seals once, after its first render (`World::seal`), so what can stay that way is bounded by what it held then.
//! [`super::jstr::Str`] seals the same way.

use std::alloc::{alloc, dealloc, handle_alloc_error, Layout};
use std::cell::{Cell, UnsafeCell};
use std::ops::Deref;
use std::ptr::NonNull;

/// The count of a sealed value.
pub(super) const SEALED: u32 = u32::MAX;

#[repr(C)]
struct Inner<T> {
    /// The owners, or [`SEALED`].
    strong: Cell<u32>,
    /// The [`SharedWeak`] handles, and one more for all the owners together while there is any.
    weak: Cell<u32>,
    value: T,
}

/// A value shared by its owners, freed when the last one lets go; `Rc` with a count that can be sealed.
pub struct Shared<T>(NonNull<Inner<T>>);

/// A handle that does not keep its value: `Weak` of a [`Shared`].
pub struct SharedWeak<T>(NonNull<Inner<T>>);

impl<T> Shared<T> {
    pub fn new(value: T) -> Shared<T> {
        let layout = Layout::new::<Inner<T>>();
        // SAFETY: `Inner` holds two counts, so the layout is not zero-sized.
        let p = unsafe { alloc(layout) }.cast::<Inner<T>>();
        let Some(p) = NonNull::new(p) else {
            handle_alloc_error(layout)
        };
        // SAFETY: freshly allocated for exactly this type.
        unsafe {
            p.as_ptr().write(Inner {
                strong: Cell::new(1),
                weak: Cell::new(1),
                value,
            })
        };
        Shared(p)
    }

    #[inline(always)]
    fn inner(&self) -> &Inner<T> {
        // SAFETY: an owner keeps the value, and so the allocation, alive.
        unsafe { self.0.as_ref() }
    }

    #[inline]
    pub fn ptr_eq(a: &Shared<T>, b: &Shared<T>) -> bool {
        a.0 == b.0
    }

    /// The address of the value, as `Rc::as_ptr` gives it.
    #[inline]
    pub fn as_ptr(this: &Shared<T>) -> *const T {
        // SAFETY: a field of a live allocation.
        unsafe { std::ptr::addr_of!((*this.0.as_ptr()).value) }
    }

    pub fn downgrade(this: &Shared<T>) -> SharedWeak<T> {
        let w = &this.inner().weak;
        w.set(w.get().checked_add(1).unwrap_or_else(|| std::process::abort()));
        SharedWeak(this.0)
    }

    /// The value, when this is its only owner and no [`SharedWeak`] names it.
    pub fn get_mut(this: &mut Shared<T>) -> Option<&mut T> {
        let inner = this.inner();
        if inner.strong.get() != 1 || inner.weak.get() != 1 {
            return None;
        }
        // SAFETY: the only owner, borrowed mutably, and no handle that could make another.
        Some(unsafe { &mut (*this.0.as_ptr()).value })
    }

    pub fn strong_count(this: &Shared<T>) -> u32 {
        this.inner().strong.get()
    }

    /// Stops counting the value's owners, so that taking and letting go of it no longer write its memory. It is
    /// never freed after this.
    pub fn seal(this: &Shared<T>) {
        this.inner().strong.set(SEALED);
    }

    #[inline]
    pub fn is_sealed(this: &Shared<T>) -> bool {
        this.inner().strong.get() == SEALED
    }

    /// The last owner is letting go: drops the value, then frees the memory unless a [`SharedWeak`] is left.
    #[cold]
    fn free(&mut self) {
        let p = self.0.as_ptr();
        // SAFETY: nothing owns the value any more, and `strong` is 0, so no `SharedWeak` can reach it again; it is
        // dropped once. The allocation stays until `weak`, which counts all the owners as one, is 0.
        unsafe {
            (*p).strong.set(0);
            std::ptr::drop_in_place(std::ptr::addr_of_mut!((*p).value));
            release_weak(self.0);
        }
    }
}

/// One [`SharedWeak`] fewer (or the owners' share of `weak`); frees the memory when it was the last.
///
/// # Safety
///
/// `p` is a live allocation of `Shared::new` and the caller gives up one count of `weak`.
unsafe fn release_weak<T>(p: NonNull<Inner<T>>) {
    // SAFETY: the caller's promise.
    let w = unsafe { &p.as_ref().weak };
    let n = w.get() - 1;
    w.set(n);
    if n == 0 {
        // SAFETY: no owner and no handle is left; the allocation was made with this layout.
        unsafe { dealloc(p.as_ptr().cast::<u8>(), Layout::new::<Inner<T>>()) };
    }
}

impl<T> Clone for Shared<T> {
    #[inline(always)]
    fn clone(&self) -> Shared<T> {
        let strong = &self.inner().strong;
        let n = strong.get();
        if n < SEALED - 1 {
            strong.set(n + 1);
        } else if n != SEALED {
            std::process::abort();
        }
        Shared(self.0)
    }
}

impl<T> Drop for Shared<T> {
    #[inline(always)]
    fn drop(&mut self) {
        let strong = &self.inner().strong;
        let n = strong.get();
        if n == SEALED {
            return;
        }
        if n == 1 {
            self.free();
            return;
        }
        strong.set(n - 1);
    }
}

impl<'de, T: serde::Deserialize<'de>> serde::Deserialize<'de> for Shared<T> {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        T::deserialize(d).map(Shared::new)
    }
}

impl<T> Deref for Shared<T> {
    type Target = T;
    #[inline(always)]
    fn deref(&self) -> &T {
        &self.inner().value
    }
}

impl<T> SharedWeak<T> {
    /// An owner of the value, while it has any.
    pub fn upgrade(&self) -> Option<Shared<T>> {
        // SAFETY: a `SharedWeak` keeps the allocation alive, so its counts can be read.
        let strong = unsafe { self.0.as_ref() }.strong.get();
        if strong == 0 {
            return None;
        }
        let owner = std::mem::ManuallyDrop::new(Shared(self.0));
        Some((*owner).clone())
    }

    /// The value's owners; 0 once it is gone.
    pub fn strong_count(&self) -> u32 {
        // SAFETY: as in `upgrade`.
        unsafe { self.0.as_ref() }.strong.get()
    }

    /// The address of the value, as `Weak::as_ptr` gives it.
    pub fn as_ptr(&self) -> *const T {
        // SAFETY: a field of a live allocation.
        unsafe { std::ptr::addr_of!((*self.0.as_ptr()).value) }
    }

    /// Whether `self` is a handle of `o`'s value.
    pub fn is(&self, o: &Shared<T>) -> bool {
        self.0 == o.0
    }
}

impl<T> Clone for SharedWeak<T> {
    fn clone(&self) -> SharedWeak<T> {
        // SAFETY: a `SharedWeak` keeps the allocation alive.
        let w = &unsafe { self.0.as_ref() }.weak;
        w.set(w.get().checked_add(1).unwrap_or_else(|| std::process::abort()));
        SharedWeak(self.0)
    }
}

impl<T> Drop for SharedWeak<T> {
    fn drop(&mut self) {
        // SAFETY: this handle's count of `weak` is given up.
        unsafe { release_weak(self.0) }
    }
}

/// `RefCell` that can be sealed: from then on a shared borrow writes nothing to it.
///
/// An unsealed cell counts its readers in its flag, as `RefCell` does. A sealed one does not, so reading the values a
/// world sealed (its module values and scopes), which is most of what a render does with them, writes nothing.
/// A sealed cell being written still refuses a reader, and a writer while it is written.
///
/// A sealed cell's readers are kept beside it instead, on a short list of this thread ([`READS`]), which a mutable
/// borrow of a sealed cell reads to refuse one while the cell is being read, as `RefCell` would, in every build.
#[repr(C)]
pub struct SealCell<T> {
    flag: Cell<isize>,
    value: UnsafeCell<T>,
}

/// The flag of a sealed cell nobody is writing, and of one being written.
const SEALED_FREE: isize = isize::MIN;
const SEALED_WRITING: isize = isize::MIN + 1;

/// How many sealed cells one thread can be reading at once by address; past that, a writer of any sealed cell is
/// refused until the reads beyond it end. Reads nest only as deep as the interpreter's own calls into itself.
const READS_KEPT: usize = 64;

/// The sealed cells being read on a thread: their addresses, newest last.
struct Reads {
    at: [Cell<usize>; READS_KEPT],
    len: Cell<usize>,
    /// Reads past the `READS_KEPT` kept: while there are any, no sealed cell may be written.
    beyond: Cell<usize>,
}

thread_local! {
    static READS: Reads = const {
        Reads {
            at: [const { Cell::new(0) }; READS_KEPT],
            len: Cell::new(0),
            beyond: Cell::new(0),
        }
    };
}

/// Notes that the sealed cell at `me` is being read.
#[inline(never)]
fn read_starts(me: usize) {
    READS.with(|r| {
        let n = r.len.get();
        if n < READS_KEPT {
            r.at[n].set(me);
            r.len.set(n + 1);
        } else {
            r.beyond.set(r.beyond.get() + 1);
        }
    })
}

/// Notes that one read of the sealed cell at `me` has ended.
#[inline(never)]
fn read_ends(me: usize) {
    READS.with(|r| {
        let n = r.len.get();
        if n > 0 && r.at[n - 1].get() == me {
            r.len.set(n - 1);
        } else if let Some(at) = r.at[..n].iter().rposition(|p| p.get() == me) {
            // Not the newest: the newest takes its place. Some read of `me` is still kept while one lives.
            r.at[at].set(r.at[n - 1].get());
            r.len.set(n - 1);
        } else {
            // A read past the kept ones.
            r.beyond.set(r.beyond.get() - 1);
        }
    })
}

/// Whether the sealed cell at `me` may be being read on this thread.
#[inline]
fn being_read(me: usize) -> bool {
    READS.with(|r| r.beyond.get() > 0 || r.at[..r.len.get()].iter().any(|p| p.get() == me))
}

/// The error of [`SealCell::try_borrow`] and [`SealCell::try_borrow_mut`].
#[derive(Debug)]
pub struct BorrowError;

impl<T> SealCell<T> {
    pub const fn new(value: T) -> SealCell<T> {
        SealCell {
            flag: Cell::new(0),
            value: UnsafeCell::new(value),
        }
    }

    /// Stops counting readers in the cell. Does nothing while it is borrowed.
    pub fn seal(&self) {
        if self.flag.get() == 0 {
            self.flag.set(SEALED_FREE);
        }
    }

    #[inline]
    pub fn is_sealed(&self) -> bool {
        self.flag.get() < 0 && self.flag.get() != -1
    }

    #[inline]
    #[track_caller]
    pub fn borrow(&self) -> Ref<'_, T> {
        match self.try_borrow() {
            Ok(r) => r,
            Err(_) => panic!("already mutably borrowed"),
        }
    }

    #[inline(always)]
    pub fn try_borrow(&self) -> Result<Ref<'_, T>, BorrowError> {
        let f = self.flag.get();
        if f >= 0 {
            if f == isize::MAX {
                std::process::abort();
            }
            self.flag.set(f + 1);
            return Ok(Ref {
                cell: self,
                read: Read::Counted,
            });
        }
        if f == SEALED_FREE {
            read_starts(self as *const SealCell<T> as usize);
            return Ok(Ref {
                cell: self,
                read: Read::Listed,
            });
        }
        Err(BorrowError)
    }

    /// A shared borrow for a read that runs nothing: on a sealed cell it is not put on the list of cells being read
    /// (in a release build), which is what most reads of the values a world sealed cost. An unsealed cell counts it
    /// as [`SealCell::borrow`] does.
    ///
    /// # Safety
    ///
    /// While the borrow lives, no script may run and nothing may borrow the cell mutably: the caller takes what it
    /// needs (clones a value, reads a kind) and drops the borrow before it calls anything that could.
    #[inline(always)]
    #[track_caller]
    pub unsafe fn peek(&self) -> Ref<'_, T> {
        let f = self.flag.get();
        if (0..isize::MAX).contains(&f) {
            self.flag.set(f + 1);
            return Ref {
                cell: self,
                read: Read::Counted,
            };
        }
        if f == SEALED_FREE && !cfg!(debug_assertions) {
            return Ref {
                cell: self,
                read: Read::Unlisted,
            };
        }
        self.peek_slow()
    }

    /// [`SealCell::peek`] of a cell being written, or of a sealed one in a debug build, which lists its reads.
    #[cold]
    #[inline(never)]
    #[track_caller]
    fn peek_slow(&self) -> Ref<'_, T> {
        self.borrow()
    }

    #[inline]
    #[track_caller]
    pub fn borrow_mut(&self) -> RefMut<'_, T> {
        match self.try_borrow_mut() {
            Ok(r) => r,
            Err(_) => panic!("already borrowed"),
        }
    }

    #[inline]
    pub fn try_borrow_mut(&self) -> Result<RefMut<'_, T>, BorrowError> {
        match self.flag.get() {
            0 => {
                self.flag.set(-1);
                Ok(RefMut {
                    cell: self,
                    sealed: false,
                })
            }
            SEALED_FREE if !being_read(self as *const SealCell<T> as usize) => {
                self.flag.set(SEALED_WRITING);
                Ok(RefMut {
                    cell: self,
                    sealed: true,
                })
            }
            _ => Err(BorrowError),
        }
    }

    /// What the cell holds, without counting a reader, as `RefCell::try_borrow_unguarded`.
    ///
    /// # Safety
    ///
    /// No mutable borrow of the cell may start while the reference lives.
    #[inline]
    pub unsafe fn try_borrow_unguarded(&self) -> Result<&T, BorrowError> {
        let f = self.flag.get();
        if f >= 0 || f == SEALED_FREE {
            // SAFETY: nobody writes it now, and the caller promises nobody will while the reference lives.
            Ok(unsafe { &*self.value.get() })
        } else {
            Err(BorrowError)
        }
    }

    pub fn get_mut(&mut self) -> &mut T {
        self.value.get_mut()
    }

    pub fn as_ptr(&self) -> *mut T {
        self.value.get()
    }

    pub fn into_inner(self) -> T {
        self.value.into_inner()
    }
}

impl<T: Default> Default for SealCell<T> {
    fn default() -> SealCell<T> {
        SealCell::new(T::default())
    }
}

/// A shared borrow of a [`SealCell`].
pub struct Ref<'a, T> {
    cell: &'a SealCell<T>,
    read: Read,
}

/// How a [`Ref`] was taken, and so what ending it undoes.
#[derive(Clone, Copy, PartialEq)]
enum Read {
    /// Counted in an unsealed cell's flag.
    Counted,
    /// Of a sealed cell, on the list of cells being read.
    Listed,
    /// Of a sealed cell, by [`SealCell::peek`]: nothing to undo.
    Unlisted,
}

impl<T> Deref for Ref<'_, T> {
    type Target = T;
    #[inline(always)]
    fn deref(&self) -> &T {
        // SAFETY: while this borrow lives, no mutable borrow of the cell can be taken: its flag refuses one, for a
        // sealed cell the list of cells being read does, and a `peek` runs nothing that could take one.
        unsafe { &*self.cell.value.get() }
    }
}

impl<T> Drop for Ref<'_, T> {
    #[inline(always)]
    fn drop(&mut self) {
        match self.read {
            Read::Counted => self.cell.flag.set(self.cell.flag.get() - 1),
            Read::Listed => read_ends(self.cell as *const SealCell<T> as usize),
            Read::Unlisted => {}
        }
    }
}

/// A mutable borrow of a [`SealCell`].
pub struct RefMut<'a, T> {
    cell: &'a SealCell<T>,
    sealed: bool,
}

impl<T> Deref for RefMut<'_, T> {
    type Target = T;
    #[inline(always)]
    fn deref(&self) -> &T {
        // SAFETY: the only borrow of the cell while it lives.
        unsafe { &*self.cell.value.get() }
    }
}

impl<T> std::ops::DerefMut for RefMut<'_, T> {
    #[inline(always)]
    fn deref_mut(&mut self) -> &mut T {
        // SAFETY: the only borrow of the cell while it lives.
        unsafe { &mut *self.cell.value.get() }
    }
}

impl<T> Drop for RefMut<'_, T> {
    #[inline]
    fn drop(&mut self) {
        self.cell.flag.set(if self.sealed { SEALED_FREE } else { 0 });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::rc::Rc;

    #[test]
    fn a_sealed_value_is_not_counted_and_not_freed() {
        let dropped = Rc::new(Cell::new(false));
        struct Probe(Rc<Cell<bool>>);
        impl Drop for Probe {
            fn drop(&mut self) {
                self.0.set(true);
            }
        }
        let a = Shared::new(Probe(dropped.clone()));
        let held = Shared::downgrade(&a);
        Shared::seal(&a);
        let b = a.clone();
        let c = held.upgrade().expect("alive");
        drop((a, b, c));
        assert_eq!(held.strong_count(), SEALED, "taking and letting go wrote nothing");
        assert!(!dropped.get());
        assert!(held.upgrade().is_some());
    }

    #[test]
    fn a_sealed_cell_is_read_without_writing_it_and_refuses_a_write_while_read() {
        let c = SealCell::new(5);
        c.seal();
        let before = c.flag.get();
        {
            let a = c.borrow();
            let b = c.borrow();
            assert_eq!(*a + *b, 10);
            assert_eq!(c.flag.get(), before);
            assert!(c.try_borrow_mut().is_err());
        }
        *c.borrow_mut() = 6;
        assert!(c.try_borrow().is_ok());
        assert_eq!(*c.borrow(), 6);
        assert_eq!(c.flag.get(), before);
        let m = c.borrow_mut();
        assert!(c.try_borrow().is_err());
        drop(m);
    }

    #[test]
    fn a_sealed_cell_read_past_the_kept_reads_refuses_every_sealed_writer() {
        let cells: Vec<SealCell<u8>> = (0..READS_KEPT + 2).map(|_| SealCell::new(0)).collect();
        cells.iter().for_each(SealCell::seal);
        let other = SealCell::new(0);
        other.seal();
        {
            let reads: Vec<_> = cells.iter().map(SealCell::borrow).collect();
            assert!(cells[0].try_borrow_mut().is_err());
            assert!(cells[READS_KEPT + 1].try_borrow_mut().is_err());
            assert!(
                other.try_borrow_mut().is_err(),
                "past the kept reads, no sealed cell may be written"
            );
            drop(reads);
        }
        for c in &cells {
            *c.borrow_mut() = 1;
        }
        *other.borrow_mut() = 1;
        // Reads ending out of order still leave each cell refused while some read of it lives.
        let a = cells[0].borrow();
        let b = cells[1].borrow();
        let a2 = cells[0].borrow();
        drop(a);
        assert!(cells[0].try_borrow_mut().is_err());
        drop(b);
        assert!(cells[1].try_borrow_mut().is_ok());
        drop(a2);
        assert!(cells[0].try_borrow_mut().is_ok());
    }

    #[test]
    fn an_unsealed_value_is_freed_by_its_last_owner() {
        let a = Shared::new(String::from("x"));
        let held = Shared::downgrade(&a);
        let b = a.clone();
        assert_eq!(Shared::strong_count(&a), 2);
        drop(a);
        assert_eq!(held.strong_count(), 1);
        drop(b);
        assert!(held.upgrade().is_none());
    }
}
