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
use std::cell::Cell;
use std::ops::Deref;
use std::ptr::NonNull;

thread_local! {
    /// Whether what is made now is kept for the life of the process, and so sealed as it is made
    /// ([`Shared::new_kept`], and every [`Shared`] read from a program): set while a process reads the code it will
    /// share with the processes made from it.
    pub static SEAL_NEW: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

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

    /// [`Shared::is_sealed`] of the `Shared` that holds `value`.
    ///
    /// # Safety
    ///
    /// `value` is the value of a live `Shared<T>`.
    #[inline]
    pub unsafe fn holds_sealed(value: &T) -> bool {
        // SAFETY: `Inner` is laid out as written (`repr(C)`), and `value` is its last field.
        unsafe {
            let inner = (value as *const T)
                .byte_sub(std::mem::offset_of!(Inner<T>, value))
                .cast::<Inner<T>>();
            (*inner).strong.get() == SEALED
        }
    }

    /// A handle of the `Shared` that holds `value`.
    ///
    /// # Safety
    ///
    /// `value` is the value of a live `Shared<T>`.
    pub unsafe fn weak_of(value: &T) -> SharedWeak<T> {
        // SAFETY: `Inner` is laid out as written (`repr(C)`), and `value` is its last field; the owner the caller
        // promises keeps the allocation alive while its handles are counted.
        unsafe {
            let inner = (value as *const T)
                .byte_sub(std::mem::offset_of!(Inner<T>, value))
                .cast::<Inner<T>>();
            let weak = &(*inner).weak;
            weak.set(weak.get().checked_add(1).unwrap_or_else(|| std::process::abort()));
            SharedWeak(NonNull::new_unchecked(inner.cast_mut()))
        }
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

impl<T> Shared<T> {
    /// [`Shared::new`], sealed when what is made now is kept ([`SEAL_NEW`]).
    pub fn new_kept(value: T) -> Shared<T> {
        let made = Shared::new(value);
        if SEAL_NEW.with(|s| s.get()) {
            Shared::seal(&made);
        }
        made
    }
}

impl<'de, T: serde::Deserialize<'de>> serde::Deserialize<'de> for Shared<T> {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Shared<T>, D::Error> {
        Ok(Shared::new_kept(T::deserialize(d)?))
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
