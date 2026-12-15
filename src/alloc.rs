//! A memory allocator that keeps small freed blocks for reuse on the threads that ask for it.
//!
//! A render allocates and frees a great many small blocks: values, objects, scopes, short strings. On a thread
//! that has called [`keep_freed_blocks`] (one that runs renders, a world, for its whole life) a freed block of
//! up to 256 bytes goes on that thread's list for its 8-byte size class, and the next allocation of that class
//! takes it back without asking the system. Every other thread, and every larger block, uses the system
//! allocator as if this one were not there.
//!
//! Every small block is allocated at its class's full size, so a block may be freed on any thread: on a
//! keeping thread it joins that thread's list, elsewhere it goes back to the system.
//!
//! A keeping thread cuts its small blocks from memory of its own, one region reserved for all of them, instead of
//! asking the system for each: a block then costs its class's size and nothing more, where the system's allocator
//! adds a header and a minimum size to every one. A server holds a hundred thousand of them, a program's whole
//! parsed form among them, so that is a tenth of its memory. A block cut from the region is reused: freed on a
//! thread that keeps blocks it goes on that thread's list, on any other thread on a list shared by all, which a
//! keeping thread takes from when its own is empty. After a collection, [`release_free_pages`] gives the system
//! back the whole pages that only free blocks of a thread's lists cover, so the region does not stay at the most a
//! render ever held. A block the system made (on a thread
//! that does not keep, or once the region is used up) is given back past [`KEEP`] free blocks per class, as before.
//!
//! Past 256 bytes, up to 64 KiB, a keeping thread cuts blocks from the region too, in four classes to each doubling
//! of size; on any other thread, or once the region is used up, such a block is the system's, at its own size, and
//! never kept on a list. So a keeping thread leaves the system's allocator nearly alone, and a process made from it
//! ([`start_afresh`]) does not write the pages of that allocator it shares.
//!
//! The code of a program is read when it is called and let go when the server rests ([`for_code`]): its blocks are cut
//! from chunks of their own, so the pages it was on go back whole instead of holding the values made while it ran.
//!
//! Opt in from a binary: `#[global_allocator] static A: lyite::alloc::Small = lyite::alloc::Small;`, then
//! `lyite::alloc::keep_freed_blocks()` on each thread that renders.

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::{Cell, UnsafeCell};
use std::ptr::null_mut;
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicPtr, AtomicU8, AtomicUsize, Ordering};

/// Classes of small blocks, 8 bytes apart up to [`SMALL`]; past it, four classes to each doubling up to [`LARGEST`].
const SMALL_CLASSES: usize = 32;
const STEP: usize = 8;
const SMALL: usize = SMALL_CLASSES * STEP;
/// Classes to each doubling past [`SMALL`].
const PER: usize = 4;
/// The largest block cut from the region.
const LARGEST: usize = 1 << 16;
const CLASSES: usize = SMALL_CLASSES + PER * (LARGEST.trailing_zeros() - SMALL.trailing_zeros()) as usize;
/// The most free blocks of one class a thread keeps that the system made; past it, a freed block goes back to the
/// system.
pub const KEEP: usize = 65_536;

/// The address space reserved for the small blocks of every keeping thread. Only the pages a block is written to
/// are ever memory.
const REGION: usize = 1 << 30;
/// What a thread takes from the region at a time.
const CHUNK: usize = 1 << 18;

/// What a chunk of the region is for: what programs make, or the code read of them.
const VALUES: usize = 0;
const CODE: usize = 1;
const KINDS: usize = 2;

/// Which of them each chunk was taken for: a freed block goes back to the lists of its own.
static KIND: [AtomicU8; REGION / CHUNK] = [const { AtomicU8::new(VALUES as u8) }; REGION / CHUNK];

/// What the block at `p`, of the region, is for.
#[inline]
fn kind_of(p: usize) -> usize {
    KIND[(p - BASE.load(Ordering::Relaxed)) / CHUNK].load(Ordering::Relaxed) as usize
}

/// While it lives, the blocks this thread asks for are cut from the chunks of one kind ([`for_code`], [`for_values`]).
pub struct For(usize);

/// For what is read of a program to be run and let go of later, all at once: its blocks share no page with others, so
/// its pages go back to the system when it goes ([`release_free_pages`]).
pub fn for_code() -> For {
    For(LOCAL.with(|l| l.kind.replace(CODE)))
}

/// For what is made while code is read and outlives it, such as a name met for the first time: one such block would
/// hold a page of code for as long as the process lives.
pub fn for_values() -> For {
    For(LOCAL.with(|l| l.kind.replace(VALUES)))
}

impl Drop for For {
    fn drop(&mut self) {
        LOCAL.with(|l| l.kind.set(self.0));
    }
}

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

/// What a thread keeps: whether it keeps freed blocks, and its lists. One thread-local, so an allocation looks it
/// up once.
struct Local {
    on: Cell<bool>,
    lists: UnsafeCell<[[List; CLASSES]; KINDS]>,
    /// What blocks are asked for now: [`VALUES`] or [`CODE`]. Each has lists and a chunk of its own.
    kind: Cell<usize>,
    /// Where the next block is cut, and where the thread's chunk of the region ends.
    next: [Cell<usize>; KINDS],
    end: [Cell<usize>; KINDS],
    /// Runs of the region this thread gave back to the system ([`release_free_pages`]), start and end: blocks are
    /// cut from them again before a new chunk is taken.
    spare: UnsafeCell<[(usize, usize); SPARE]>,
    spares: Cell<usize>,
}

/// The most runs a thread keeps given back at once; past it, free blocks stay on their lists.
const SPARE: usize = 512;
/// The system's page, the smallest piece the system takes back.
const PAGE: usize = 4096;

thread_local! {
    // No destructor, so it can be used at any moment, even while the thread ends.
    static LOCAL: Local = const {
        Local {
            on: Cell::new(false),
            lists: UnsafeCell::new([[EMPTY; CLASSES]; KINDS]),
            kind: Cell::new(VALUES),
            next: [const { Cell::new(0) }; KINDS],
            end: [const { Cell::new(0) }; KINDS],
            spare: UnsafeCell::new([(0, 0); SPARE]),
            spares: Cell::new(0),
        }
    };
    // Registered by `keep_freed_blocks`: when the thread ends it returns the kept blocks to the system.
    static END: EndOfThread = const { EndOfThread };
}

struct EndOfThread;

impl Drop for EndOfThread {
    fn drop(&mut self) {
        LOCAL.with(|l| {
            l.on.set(false);
            let lists = unsafe { &mut *l.lists.get() };
            for (c, list) in lists.iter_mut().flat_map(|of| of.iter_mut().enumerate()) {
                let mut p = std::mem::replace(list, EMPTY).head;
                while !p.is_null() {
                    let next = unsafe { *(p as *mut *mut u8) };
                    if in_region(p) {
                        share(c, p);
                    } else {
                        unsafe { System.dealloc(p, class_layout(c)) };
                    }
                    p = next;
                }
            }
        });
    }
}

/// The start of the region, once reserved; 0 before, 1 where the system would not reserve it.
static BASE: AtomicUsize = AtomicUsize::new(0);
/// How much of the region threads have taken.
static TAKEN: AtomicUsize = AtomicUsize::new(0);
/// Free blocks of the region that a thread without a list of its own gave up, by kind and class: a keeping thread takes
/// the whole list when its own is empty. Blocks are only pushed one at a time, and a list is only taken whole, so
/// no block is ever seen under another's hands.
static SHARED: [[AtomicPtr<u8>; CLASSES]; KINDS] = [const { [const { AtomicPtr::new(null_mut()) }; CLASSES] }; KINDS];

/// Whether `p` is a block of the region.
#[inline]
fn in_region(p: *mut u8) -> bool {
    let base = BASE.load(Ordering::Relaxed);
    base > 1 && (p as usize).wrapping_sub(base) < REGION
}

/// Gives a freed block of the region, of class `c`, to every thread.
fn share(c: usize, p: *mut u8) {
    let head = &SHARED[kind_of(p as usize)][c];
    let mut old = head.load(Ordering::Relaxed);
    loop {
        // SAFETY: the block is free and holds nothing, and `p` is the only way to it.
        unsafe { *(p as *mut *mut u8) = old };
        match head.compare_exchange_weak(old, p, Ordering::Release, Ordering::Relaxed) {
            Ok(_) => return,
            Err(now) => old = now,
        }
    }
}

/// Reserves the region the first time it is asked for.
fn reserve() -> usize {
    let base = BASE.load(Ordering::Acquire);
    if base != 0 {
        return base;
    }
    let got = region();
    match BASE.compare_exchange(0, got, Ordering::AcqRel, Ordering::Acquire) {
        Ok(_) => got,
        Err(other) => {
            // Another thread reserved it first: give this one back.
            if got > 1 {
                release(got);
            }
            other
        }
    }
}

#[cfg(unix)]
fn map(len: usize) -> usize {
    extern "C" {
        fn mmap(addr: *mut u8, len: usize, prot: i32, flags: i32, fd: i32, offset: i64) -> *mut u8;
    }
    const PROT_READ: i32 = 1;
    const PROT_WRITE: i32 = 2;
    const MAP_PRIVATE: i32 = 2;
    #[cfg(any(target_os = "macos", target_os = "ios"))]
    const MAP_ANON_NORESERVE: i32 = 0x1000;
    #[cfg(all(
        not(any(target_os = "macos", target_os = "ios")),
        any(target_os = "linux", target_os = "android")
    ))]
    const MAP_ANON_NORESERVE: i32 = 0x20 | 0x4000;
    #[cfg(not(any(target_os = "macos", target_os = "ios", target_os = "linux", target_os = "android")))]
    const MAP_ANON_NORESERVE: i32 = 0x1000;
    // SAFETY: an anonymous private mapping at an address the system picks; its owner unmaps it only when done.
    let p = unsafe {
        mmap(
            null_mut(),
            len,
            PROT_READ | PROT_WRITE,
            MAP_PRIVATE | MAP_ANON_NORESERVE,
            -1,
            0,
        )
    };
    if p.is_null() || p as isize == -1 {
        return 1;
    }
    // The pages written are few and far apart: a huge page would hold a thousand times what is used of it.
    #[cfg(target_os = "linux")]
    {
        extern "C" {
            fn madvise(addr: *mut u8, len: usize, advice: i32) -> i32;
        }
        const MADV_NOHUGEPAGE: i32 = 15;
        // SAFETY: advice on the mapping made above; it changes how pages are backed, not what they hold.
        unsafe { madvise(p, len, MADV_NOHUGEPAGE) };
    }
    p as usize
}

#[cfg(not(unix))]
fn map(_: usize) -> usize {
    1
}

#[cfg(unix)]
fn unmap(base: usize, len: usize) {
    extern "C" {
        fn munmap(addr: *mut u8, len: usize) -> i32;
    }
    // SAFETY: a mapping `map` made, which the caller no longer uses.
    unsafe { munmap(base as *mut u8, len) };
}

#[cfg(not(unix))]
fn unmap(_: usize, _: usize) {}

fn region() -> usize {
    map(REGION)
}

fn release(base: usize) {
    unmap(base, REGION)
}

/// Reserves `len` bytes of zeroed memory straight from the system, outside the allocator: no limit or count sees it,
/// and the system backs a page only once it is written, so a large reservation that is mostly never touched costs
/// only what is touched. `None` where the system has no such mapping, or it refused.
pub fn reserve_pages(len: usize) -> Option<*mut u8> {
    let p = map(len);
    (p > 1).then_some(p as *mut u8)
}

/// Gives back what [`reserve_pages`] took, `len` the same.
///
/// # Safety
///
/// `p` came from `reserve_pages(len)`, and nothing uses it any more.
pub unsafe fn release_pages(p: *mut u8, len: usize) {
    unmap(p as usize, len)
}

/// Cuts a block of class `c` from this thread's chunk of the region, or `None` when the region is not there or used
/// up.
#[inline]
fn cut(l: &Local, c: usize) -> Option<*mut u8> {
    let size = class_size(c);
    let kind = l.kind.get();
    let at = l.next[kind].get();
    if at + size <= l.end[kind].get() {
        l.next[kind].set(at + size);
        return Some(at as *mut u8);
    }
    cut_slow(l, size)
}

#[cold]
fn cut_slow(l: &Local, size: usize) -> Option<*mut u8> {
    // A run given back to the system comes first: its pages are memory again only once a block is cut from them.
    let kind = l.kind.get();
    let n = l.spares.get();
    // SAFETY: this thread's own runs.
    let spare = unsafe { &mut *l.spare.get() };
    let fits = |&k: &usize| spare[k].1 - spare[k].0 >= size && kind_of(spare[k].0) == kind;
    if let Some(k) = (0..n).rev().find(fits) {
        let (start, end) = spare[k];
        spare[k] = spare[n - 1];
        l.spares.set(n - 1);
        l.next[kind].set(start + size);
        l.end[kind].set(end);
        return Some(start as *mut u8);
    }
    let base = reserve();
    if base <= 1 {
        return None;
    }
    let at = TAKEN.fetch_add(CHUNK, Ordering::Relaxed);
    if at + CHUNK > REGION {
        // Used up: stay where it ends, so no thread asks again.
        TAKEN.store(REGION, Ordering::Relaxed);
        return None;
    }
    KIND[at / CHUNK].store(kind as u8, Ordering::Relaxed);
    l.next[kind].set(base + at + size);
    l.end[kind].set(base + at + CHUNK);
    Some((base + at) as *mut u8)
}

/// Asks the system allocator of a long-running server to give memory back instead of growing to the largest request
/// it has seen: glibc raises its threshold for what it maps separately each time such a block is freed, so after one
/// large request body every later one is cut from the arena and stays in the process. Other systems are left alone.
pub fn return_memory_to_system() {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    {
        extern "C" {
            fn mallopt(param: i32, value: i32) -> i32;
        }
        const M_TRIM_THRESHOLD: i32 = -1;
        const M_MMAP_THRESHOLD: i32 = -3;
        const M_ARENA_MAX: i32 = -8;
        // SAFETY: `mallopt` only sets tuning values of the allocator.
        unsafe {
            mallopt(M_MMAP_THRESHOLD, 128 << 10);
            mallopt(M_TRIM_THRESHOLD, 256 << 10);
            // A second thread otherwise gets an arena of its own, a few hundred kilobytes for the little a server's
            // threads allocate apart from the renders, which cut theirs from the region.
            mallopt(M_ARENA_MAX, 1);
        }
    }
}

/// Gives the system back every whole page of the region that only free blocks of this thread's lists cover, and
/// keeps each such run of free blocks to cut new blocks from, instead of on the lists. For a thread that keeps
/// freed blocks, after a collection: the region otherwise stays at the most a render ever held, though most of it
/// may be free again. Allocates nothing through this allocator, so the lists hold still while it runs.
pub fn release_free_pages() {
    let _ = LOCAL.try_with(|l| {
        if !l.on.get() || BASE.load(Ordering::Relaxed) <= 1 {
            return;
        }
        // SAFETY: only this thread touches its lists, and nothing below allocates through them.
        unsafe { release_from(l) }
    });
}

#[cfg(any(target_os = "linux", target_os = "android", target_os = "macos", target_os = "ios"))]
unsafe fn give_back(start: usize, len: usize) {
    extern "C" {
        fn madvise(addr: *mut u8, len: usize, advice: i32) -> i32;
    }
    // Linux: the pages go at once and read as zeros when next touched. Apple's systems take them back only with
    // this advice, which also takes them off the process's footprint.
    #[cfg(any(target_os = "linux", target_os = "android"))]
    const ADVICE: i32 = 4; // MADV_DONTNEED
    #[cfg(any(target_os = "macos", target_os = "ios"))]
    const ADVICE: i32 = 7; // MADV_FREE_REUSABLE
                           // SAFETY: whole pages of the region that no live block is on; what they held is never read again.
    unsafe { madvise(start as *mut u8, len, ADVICE) };
}

#[cfg(not(any(target_os = "linux", target_os = "android", target_os = "macos", target_os = "ios")))]
unsafe fn give_back(_: usize, _: usize) {}

unsafe fn release_from(l: &Local) {
    let lists = unsafe { &mut *l.lists.get() };
    let mut count = 0usize;
    for list in lists.iter().flatten() {
        let mut p = list.head;
        while !p.is_null() {
            count += in_region(p) as usize;
            p = unsafe { *(p as *mut *mut u8) };
        }
    }
    if count == 0 || l.spares.get() == SPARE {
        return;
    }
    // Each free block of the region: where it starts and its size, a size of 0 once it is given back.
    let Ok(layout) = Layout::array::<(usize, usize)>(count) else {
        return;
    };
    let table = unsafe { System.alloc(layout) } as *mut (usize, usize);
    if table.is_null() {
        return;
    }
    // SAFETY: `count` slots, each written below before it is read.
    let blocks = unsafe { std::slice::from_raw_parts_mut(table, count) };
    let mut n = 0;
    for (c, list) in lists.iter().flat_map(|of| of.iter().enumerate()) {
        let mut p = list.head;
        while !p.is_null() {
            if in_region(p) {
                blocks[n] = (p as usize, class_size(c));
                n += 1;
            }
            p = unsafe { *(p as *mut *mut u8) };
        }
    }
    blocks.sort_unstable();
    // Each run of free blocks one after another that covers a whole page: its pages go back, and the run is kept
    // to cut from, so the blocks in it leave their lists.
    let before = l.spares.get();
    let mut i = 0;
    while i < count && l.spares.get() < SPARE {
        let start = blocks[i].0;
        let mut end = start + blocks[i].1;
        let mut j = i + 1;
        // A run stays within the chunks of one kind, whose lists its blocks came from.
        while j < count && blocks[j].0 == end && kind_of(end) == kind_of(start) {
            end += blocks[j].1;
            j += 1;
        }
        let first = (start + PAGE - 1) & !(PAGE - 1);
        let last = end & !(PAGE - 1);
        if last > first {
            for block in &mut blocks[i..j] {
                block.1 = 0;
            }
            let k = l.spares.get();
            unsafe { (*l.spare.get())[k] = (start, end) };
            l.spares.set(k + 1);
        }
        i = j;
    }
    if l.spares.get() > before {
        // The lists again, without the blocks of the runs kept; their links are read here, so their pages go back
        // only after.
        for list in lists.iter_mut().flatten() {
            let mut kept: *mut u8 = null_mut();
            let mut tail: *mut u8 = null_mut();
            let mut p = list.head;
            while !p.is_null() {
                let next = unsafe { *(p as *mut *mut u8) };
                let gone = in_region(p)
                    && blocks
                        .binary_search_by(|b| b.0.cmp(&(p as usize)))
                        .is_ok_and(|at| blocks[at].1 == 0);
                if !gone {
                    if tail.is_null() {
                        kept = p;
                    } else {
                        unsafe { *(tail as *mut *mut u8) = p };
                    }
                    tail = p;
                }
                p = next;
            }
            if !tail.is_null() {
                unsafe { *(tail as *mut *mut u8) = null_mut() };
            }
            list.head = kept;
        }
        for k in before..l.spares.get() {
            let (start, end) = unsafe { (*l.spare.get())[k] };
            let first = (start + PAGE - 1) & !(PAGE - 1);
            unsafe { give_back(first, (end & !(PAGE - 1)) - first) };
        }
    }
    unsafe { System.dealloc(table as *mut u8, layout) };
}

/// How much of the region the process this one was made from ([`start_afresh`]) had cut: its pages are shared with
/// that process until written.
static INHERITED: AtomicUsize = AtomicUsize::new(0);
/// Where the system allocator's heap ended when this process was made from another ([`start_afresh`]): a block below
/// it that the system made is one the other process made, on a page the two share.
static INHERITED_HEAP: AtomicUsize = AtomicUsize::new(0);

/// Whether `p`, a block the system made, is on the heap this process shares with the one it was made from.
#[inline]
fn inherited_from_system(p: *mut u8) -> bool {
    (p as usize) < INHERITED_HEAP.load(Ordering::Relaxed)
}

/// Whether `p` is in memory this process shares with the one it was made from ([`start_afresh`]): something that
/// process made, which this one should read and not write, so the page stays shared. Always `false` in a process
/// not made that way.
#[inline]
pub fn inherited(p: *const u8) -> bool {
    let heap = INHERITED_HEAP.load(Ordering::Relaxed);
    if heap == 0 {
        return false;
    }
    if in_region(p as *mut u8) {
        return (p as usize) - BASE.load(Ordering::Relaxed) < INHERITED.load(Ordering::Relaxed);
    }
    (p as usize) < heap
}

#[cfg(target_os = "linux")]
fn heap_end() -> usize {
    extern "C" {
        fn sbrk(increment: isize) -> *mut u8;
    }
    // SAFETY: asks where the heap ends and moves nothing.
    unsafe { sbrk(0) as usize }
}

#[cfg(not(target_os = "linux"))]
fn heap_end() -> usize {
    0
}

/// For a process just made from another one (`fork`) that shares its memory: blocks are cut from new pages only,
/// and a block the other process made is not reused or given back once freed, so the pages the two share are not
/// written and stay shared. Call it on the one thread the new process has, before it allocates.
pub fn start_afresh() {
    INHERITED.store(TAKEN.load(Ordering::Relaxed), Ordering::Relaxed);
    INHERITED_HEAP.store(heap_end(), Ordering::Relaxed);
    for head in SHARED.iter().flatten() {
        head.store(null_mut(), Ordering::Relaxed);
    }
    LOCAL.with(|l| {
        // SAFETY: this thread's own lists; nothing else reads them.
        unsafe { *l.lists.get() = [[EMPTY; CLASSES]; KINDS] };
        l.spares.set(0);
        // The rest of the current chunk may share a page with blocks already cut.
        for at in l.next.iter().chain(&l.end) {
            at.set(0);
        }
    });
}

/// Makes this thread keep small freed blocks for reuse, for the rest of its life. For a thread that renders;
/// it has an effect only when [`Small`] is the global allocator.
pub fn keep_freed_blocks() {
    // Registering the end-of-thread hook may allocate: that happens while the thread is still off.
    let _ = END.try_with(|_| ());
    LOCAL.with(|l| l.on.set(true));
}

#[inline]
fn class(layout: &Layout) -> Option<usize> {
    let size = layout.size();
    if size == 0 || size > LARGEST || layout.align() > STEP {
        return None;
    }
    if size <= SMALL {
        return Some((size - 1) / STEP);
    }
    let s = size - 1;
    let doubling = (usize::BITS - 1 - s.leading_zeros()) as usize - SMALL.trailing_zeros() as usize;
    let base = SMALL << doubling;
    Some(SMALL_CLASSES + doubling * PER + (s - base) / (base / PER))
}

/// The size of a block of class `c`.
#[inline]
fn class_size(c: usize) -> usize {
    if c < SMALL_CLASSES {
        return (c + 1) * STEP;
    }
    let k = c - SMALL_CLASSES;
    let base = SMALL << (k / PER);
    base + (k % PER + 1) * (base / PER)
}

#[inline]
fn class_layout(class: usize) -> Layout {
    unsafe { Layout::from_size_align_unchecked((class + 1) * STEP, STEP) }
}

/// The most live bytes the process may hold, or 0 for no limit. See [`limit_memory`].
static LIMIT: AtomicUsize = AtomicUsize::new(0);
/// The bytes allocated and not yet freed since the limit was set. Signed: a block made before the limit was set
/// and freed after it takes it below zero.
static LIVE: AtomicIsize = AtomicIsize::new(0);
static EXCEEDED: AtomicBool = AtomicBool::new(false);

/// The exit code of a process that passed its memory limit.
pub const OVER_LIMIT: i32 = 3;

/// Counts the bytes this process holds, and ends it with a message and [`OVER_LIMIT`] when they pass `megabytes`.
/// A process that grows without bound is stopped by its own count before the system's out-of-memory kill takes
/// the container it runs in. Counts allocations from now on, whichever thread makes them; 0 turns it off.
pub fn limit_memory(megabytes: usize) {
    LIVE.store(0, Ordering::Relaxed);
    LIMIT.store(megabytes.saturating_mul(1 << 20), Ordering::Relaxed);
}

/// The `<n>` of `--max-memory <n>`, taken out of `args`; `Ok(None)` when it is not there.
pub fn take_limit_flag(args: &[String]) -> Result<(Option<usize>, Vec<String>), String> {
    let mut rest = Vec::new();
    let mut limit = None;
    let mut it = args.iter();
    while let Some(a) = it.next() {
        if a == "--max-memory" {
            let value = it.next().ok_or("--max-memory needs a number of megabytes")?;
            match value.parse::<usize>() {
                Ok(n) if n > 0 => limit = Some(n),
                _ => return Err(format!("--max-memory needs a number of megabytes, not {value}")),
            }
        } else {
            rest.push(a.clone());
        }
    }
    Ok((limit, rest))
}

#[inline]
fn charge(size: usize) {
    let limit = LIMIT.load(Ordering::Relaxed);
    if limit != 0 {
        let live = LIVE.fetch_add(size as isize, Ordering::Relaxed) + size as isize;
        if live > limit as isize {
            stop(limit);
        }
    }
}

#[inline]
fn uncharge(size: usize) {
    if LIMIT.load(Ordering::Relaxed) != 0 {
        LIVE.fetch_sub(size as isize, Ordering::Relaxed);
    }
}

/// Says so and exits. Allocates nothing: the message is written from a stack buffer.
#[cold]
#[inline(never)]
fn stop(limit: usize) -> ! {
    use std::io::Write;
    thread_local! {
        static STOPPING: Cell<bool> = const { Cell::new(false) };
    }
    if STOPPING.try_with(|s| s.replace(true)).unwrap_or(true) {
        // Ending the process allocated again on this thread: end it without more.
        std::process::abort();
    }
    if EXCEEDED.swap(true, Ordering::SeqCst) {
        // Another thread is ending the process: this one waits for it.
        loop {
            std::thread::sleep(std::time::Duration::from_secs(1));
        }
    }
    let mut digits = [0u8; 20];
    let mut at = digits.len();
    let mut n = limit >> 20;
    loop {
        at -= 1;
        digits[at] = b'0' + (n % 10) as u8;
        n /= 10;
        if n == 0 {
            break;
        }
    }
    // The raw descriptor: the standard stream's lock may allocate.
    use std::os::fd::FromRawFd;
    let mut err = std::mem::ManuallyDrop::new(unsafe { std::fs::File::from_raw_fd(2) });
    let _ = err.write_all(b"lyite: out of memory: the process passed its limit of ");
    let _ = err.write_all(&digits[at..]);
    let _ = err.write_all(b" MiB (--max-memory); it stopped, and wrote nothing more\n");
    std::process::exit(OVER_LIMIT);
}

pub struct Small;

unsafe impl GlobalAlloc for Small {
    #[inline]
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let p = unsafe { self.take(layout) };
        if !p.is_null() {
            charge(layout.size());
        }
        p
    }

    #[inline]
    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        uncharge(layout.size());
        unsafe { self.give(ptr, layout) }
    }
}

impl Small {
    #[inline]
    unsafe fn take(&self, layout: Layout) -> *mut u8 {
        let Some(c) = class(&layout) else {
            return unsafe { System.alloc(layout) };
        };
        if c >= SMALL_CLASSES {
            // A larger block comes from the region on a thread that keeps, else from the system at its own size; it is
            // never kept on a list unless the region made it.
            let p = LOCAL.with(|l| unsafe {
                if !l.on.get() {
                    return null_mut();
                }
                let list = &mut (*l.lists.get())[l.kind.get()][c];
                let p = list.head;
                if !p.is_null() {
                    list.head = *(p as *mut *mut u8);
                    return p;
                }
                let p = SHARED[l.kind.get()][c].swap(null_mut(), Ordering::Acquire);
                if !p.is_null() {
                    list.head = *(p as *mut *mut u8);
                    return p;
                }
                cut(l, c).unwrap_or(null_mut())
            });
            return if p.is_null() {
                unsafe { System.alloc(layout) }
            } else {
                p
            };
        }
        let p = LOCAL.with(|l| unsafe {
            if !l.on.get() {
                return null_mut();
            }
            let list = &mut (*l.lists.get())[l.kind.get()][c];
            let mut p = list.head;
            if p.is_null() {
                // Blocks other threads freed come first, then a fresh one from this thread's chunk.
                p = SHARED[l.kind.get()][c].swap(null_mut(), Ordering::Acquire);
                if !p.is_null() {
                    list.head = *(p as *mut *mut u8);
                    // The list's length is a count of what the system made; blocks of the region are not counted.
                    return p;
                }
                return cut(l, c).unwrap_or(null_mut());
            }
            list.head = *(p as *mut *mut u8);
            if !in_region(p) {
                list.len -= 1;
            }
            p
        });
        if !p.is_null() {
            return p;
        }
        unsafe { System.alloc(class_layout(c)) }
    }

    #[inline]
    unsafe fn give(&self, ptr: *mut u8, layout: Layout) {
        let ours = in_region(ptr);
        if !ours && inherited_from_system(ptr) {
            // The system allocator would write its bookkeeping into a page shared with the process this one was made
            // from. The block stays where it is.
            return;
        }
        let Some(c) = class(&layout) else {
            return unsafe { System.dealloc(ptr, layout) };
        };
        if !ours && c >= SMALL_CLASSES {
            return unsafe { System.dealloc(ptr, layout) };
        }
        if ours && (ptr as usize) - BASE.load(Ordering::Relaxed) < INHERITED.load(Ordering::Relaxed) {
            // A block the process it was made from cut: its page is shared with that process, and linking the block
            // into a list would write it. It stays where it is.
            return;
        }
        let kept = LOCAL.with(|l| unsafe {
            if !l.on.get() {
                return false;
            }
            let kind = if ours { kind_of(ptr as usize) } else { VALUES };
            let list = &mut (*l.lists.get())[kind][c];
            if !ours {
                // Blocks the system made are kept only so far.
                if list.len >= KEEP {
                    return false;
                }
                list.len += 1;
            }
            *(ptr as *mut *mut u8) = list.head;
            list.head = ptr;
            true
        });
        if !kept {
            if ours {
                share(c, ptr);
            } else {
                unsafe { System.dealloc(ptr, class_layout(c)) }
            }
        }
    }
}
