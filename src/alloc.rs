//! A memory allocator that keeps small freed blocks for reuse on the threads that ask for it.
//!
//! A render allocates and frees a great many small blocks: values, objects, scopes, short strings. On a thread
//! that has called [`keep_freed_blocks`] (one that runs renders, a world, for its whole life) a freed block of
//! up to 256 bytes goes on that thread's list for its 16-byte size class, and the next allocation of that class
//! takes it back without asking the system. Every other thread, and every larger block, uses the system
//! allocator as if this one were not there.
//!
//! Every small block is allocated at its class's full size, so a block may be freed on any thread: on a
//! keeping thread it joins that thread's list, elsewhere it goes back to the system. A thread keeps at most
//! [`KEEP`] free blocks per class and returns them all to the system when it ends.
//!
//! Opt in from a binary: `#[global_allocator] static A: lyite::alloc::Small = lyite::alloc::Small;`, then
//! `lyite::alloc::keep_freed_blocks()` on each thread that renders.

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::{Cell, UnsafeCell};
use std::ptr::null_mut;

const CLASSES: usize = 16;
const STEP: usize = 16;
/// The most free blocks of one class a thread keeps; past it, a freed block goes back to the system.
pub const KEEP: usize = 65_536;

/// The free blocks of one size class, linked through the blocks themselves.
#[derive(Clone, Copy)]
struct List {
    head: *mut u8,
    len: usize,
}

const EMPTY: List = List {
    head: null_mut(),
    len: 0,
};

struct Lists(UnsafeCell<[List; CLASSES]>);

const OFF: u8 = 0;
const ON: u8 = 1;

thread_local! {
    // Neither has a destructor, so both can be used at any moment, even while the thread ends.
    static LISTS: Lists = const { Lists(UnsafeCell::new([EMPTY; CLASSES])) };
    static STATE: Cell<u8> = const { Cell::new(OFF) };
    // Registered by `keep_freed_blocks`: when the thread ends it returns the kept blocks to the system.
    static END: EndOfThread = const { EndOfThread };
}

struct EndOfThread;

impl Drop for EndOfThread {
    fn drop(&mut self) {
        STATE.with(|s| s.set(OFF));
        LISTS.with(|l| {
            let lists = unsafe { &mut *l.0.get() };
            for (c, list) in lists.iter_mut().enumerate() {
                let mut p = std::mem::replace(list, EMPTY).head;
                while !p.is_null() {
                    let next = unsafe { *(p as *mut *mut u8) };
                    unsafe { System.dealloc(p, class_layout(c)) };
                    p = next;
                }
            }
        });
    }
}

/// Makes this thread keep small freed blocks for reuse, for the rest of its life. For a thread that renders;
/// it has an effect only when [`Small`] is the global allocator.
pub fn keep_freed_blocks() {
    // Registering the end-of-thread hook may allocate: that happens while the thread is still OFF.
    let _ = END.try_with(|_| ());
    STATE.with(|s| s.set(ON));
}

#[inline]
fn on() -> bool {
    STATE.try_with(|s| s.get() == ON).unwrap_or(false)
}

#[inline]
fn class(layout: &Layout) -> Option<usize> {
    (layout.size() > 0 && layout.size() <= CLASSES * STEP && layout.align() <= STEP).then(|| (layout.size() - 1) / STEP)
}

#[inline]
fn class_layout(class: usize) -> Layout {
    unsafe { Layout::from_size_align_unchecked((class + 1) * STEP, STEP) }
}

pub struct Small;

unsafe impl GlobalAlloc for Small {
    #[inline]
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let Some(c) = class(&layout) else {
            return unsafe { System.alloc(layout) };
        };
        if on() {
            let p = LISTS.with(|l| unsafe {
                let list = &mut (*l.0.get())[c];
                let p = list.head;
                if !p.is_null() {
                    list.head = *(p as *mut *mut u8);
                    list.len -= 1;
                }
                p
            });
            if !p.is_null() {
                return p;
            }
        }
        unsafe { System.alloc(class_layout(c)) }
    }

    #[inline]
    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        let Some(c) = class(&layout) else {
            return unsafe { System.dealloc(ptr, layout) };
        };
        if on() {
            let kept = LISTS.with(|l| unsafe {
                let list = &mut (*l.0.get())[c];
                if list.len >= KEEP {
                    return false;
                }
                *(ptr as *mut *mut u8) = list.head;
                list.head = ptr;
                list.len += 1;
                true
            });
            if kept {
                return;
            }
        }
        unsafe { System.dealloc(ptr, class_layout(c)) }
    }
}
