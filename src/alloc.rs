//! A memory allocator that keeps small freed blocks for reuse on the threads that ask for it.
//!
//! A render allocates and frees a great many small blocks: values, objects, scopes, short strings. On a thread
//! that has called [`keep_freed_blocks`] (one that runs renders, a world, for its whole life) a freed block of
//! up to 256 bytes goes on that thread's list for its 16-byte size class, and the next allocation of that class
//! takes it back without asking the system. Every other thread, and every larger block, uses the system
//! allocator as if this one were not there.
//!
//! Every small block is allocated at its class's full size, so a block may be freed on any thread: on a
//! keeping thread it joins that thread's list, elsewhere it goes back to the system.
//!
//! A keeping thread cuts its small blocks from memory of its own, one region reserved for all of them, instead of
//! asking the system for each: a block then costs its class's size and nothing more, where the system's allocator
//! adds a header and a minimum size to every one. A server holds a hundred thousand of them, a program's whole
//! parsed form among them, so that is a tenth of its memory. A block cut from the region is never given back to the
//! system, only reused: freed on a thread that keeps blocks it goes on that thread's list, on any other thread on a
//! list shared by all, which a keeping thread takes from when its own is empty. A block the system made (on a thread
//! that does not keep, or once the region is used up) is given back past [`KEEP`] free blocks per class, as before.
//!
//! Opt in from a binary: `#[global_allocator] static A: lyite::alloc::Small = lyite::alloc::Small;`, then
//! `lyite::alloc::keep_freed_blocks()` on each thread that renders.

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::{Cell, UnsafeCell};
use std::ptr::null_mut;
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicPtr, AtomicUsize, Ordering};

const CLASSES: usize = 32;
const STEP: usize = 8;
/// The most free blocks of one class a thread keeps that the system made; past it, a freed block goes back to the
/// system.
pub const KEEP: usize = 65_536;

/// The address space reserved for the small blocks of every keeping thread. Only the pages a block is written to
/// are ever memory.
const REGION: usize = 1 << 30;
/// What a thread takes from the region at a time.
const CHUNK: usize = 1 << 18;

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
    lists: UnsafeCell<[List; CLASSES]>,
    /// Where the next block is cut, and where the thread's chunk of the region ends.
    next: Cell<usize>,
    end: Cell<usize>,
}

thread_local! {
    // No destructor, so it can be used at any moment, even while the thread ends.
    static LOCAL: Local = const {
        Local { on: Cell::new(false), lists: UnsafeCell::new([EMPTY; CLASSES]), next: Cell::new(0), end: Cell::new(0) }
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
            for (c, list) in lists.iter_mut().enumerate() {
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
/// Free blocks of the region that a thread without a list of its own gave up, by class: a keeping thread takes
/// the whole list when its own is empty. Blocks are only pushed one at a time, and a list is only taken whole, so
/// no block is ever seen under another's hands.
static SHARED: [AtomicPtr<u8>; CLASSES] = [const { AtomicPtr::new(null_mut()) }; CLASSES];

/// Whether `p` is a block of the region.
#[inline]
fn in_region(p: *mut u8) -> bool {
    let base = BASE.load(Ordering::Relaxed);
    base > 1 && (p as usize).wrapping_sub(base) < REGION
}

/// Gives a freed block of the region, of class `c`, to every thread.
fn share(c: usize, p: *mut u8) {
    let head = &SHARED[c];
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
fn region() -> usize {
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
    // SAFETY: an anonymous private mapping at an address the system picks; it is never unmapped while threads run.
    let p = unsafe {
        mmap(
            null_mut(),
            REGION,
            PROT_READ | PROT_WRITE,
            MAP_PRIVATE | MAP_ANON_NORESERVE,
            -1,
            0,
        )
    };
    if p.is_null() || p as isize == -1 {
        return 1;
    }
    // Blocks are small and the pages a thread writes are few: a huge page would hold a thousand times what is
    // used of it.
    #[cfg(target_os = "linux")]
    {
        extern "C" {
            fn madvise(addr: *mut u8, len: usize, advice: i32) -> i32;
        }
        const MADV_NOHUGEPAGE: i32 = 15;
        // SAFETY: advice on the mapping made above; it changes how pages are backed, not what they hold.
        unsafe { madvise(p, REGION, MADV_NOHUGEPAGE) };
    }
    p as usize
}

#[cfg(not(unix))]
fn region() -> usize {
    1
}

#[cfg(unix)]
fn release(base: usize) {
    extern "C" {
        fn munmap(addr: *mut u8, len: usize) -> i32;
    }
    // SAFETY: the mapping this call made, which nothing else has seen.
    unsafe { munmap(base as *mut u8, REGION) };
}

#[cfg(not(unix))]
fn release(_: usize) {}

/// Cuts a block of class `c` from this thread's chunk of the region, or `None` when the region is not there or used
/// up.
#[inline]
fn cut(l: &Local, c: usize) -> Option<*mut u8> {
    let size = (c + 1) * STEP;
    let at = l.next.get();
    if at + size <= l.end.get() {
        l.next.set(at + size);
        return Some(at as *mut u8);
    }
    cut_slow(l, size)
}

#[cold]
fn cut_slow(l: &Local, size: usize) -> Option<*mut u8> {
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
    l.next.set(base + at + size);
    l.end.set(base + at + CHUNK);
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
        // SAFETY: `mallopt` only sets two tuning values of the allocator.
        unsafe {
            mallopt(M_MMAP_THRESHOLD, 128 << 10);
            mallopt(M_TRIM_THRESHOLD, 256 << 10);
        }
    }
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
    (layout.size() > 0 && layout.size() <= CLASSES * STEP && layout.align() <= STEP).then(|| (layout.size() - 1) / STEP)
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
        let p = LOCAL.with(|l| unsafe {
            if !l.on.get() {
                return null_mut();
            }
            let list = &mut (*l.lists.get())[c];
            let mut p = list.head;
            if p.is_null() {
                // Blocks other threads freed come first, then a fresh one from this thread's chunk.
                p = SHARED[c].swap(null_mut(), Ordering::Acquire);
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
        let Some(c) = class(&layout) else {
            return unsafe { System.dealloc(ptr, layout) };
        };
        let ours = in_region(ptr);
        let kept = LOCAL.with(|l| unsafe {
            if !l.on.get() {
                return false;
            }
            let list = &mut (*l.lists.get())[c];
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
