//! A fiber: a function that runs on a stack of its own and can stop part way, to be continued later where it
//! stopped. A generator's body runs on one, so a `yield` anywhere inside it (in an argument, a loop head, a
//! `finally`, a destructuring default) stops the body with everything it was doing kept as it was, on its stack.
//!
//! Switching is a few instructions that save the registers a function must keep, change the stack pointer and
//! restore the other side's: no thread, no lock, nothing shared. Code that never makes a generator never touches
//! any of this. The switch is written for x86-64 and AArch64 on Unix systems; elsewhere [`Fiber::new`] answers
//! `None` and a generator stops the render as unsupported, as it did before fibers existed.
//!
//! A stack is reserved address space with a guard page below it; the system commits a page only when it is first
//! touched. Stacks of finished fibers are kept on the thread for reuse.

use std::cell::{Cell, RefCell};

/// The size of a fiber's stack. The interpreter keeps a render within [`super::interp::STACK_BUDGET`] of where
/// its stack starts; this leaves room past that for native code between two of its checks.
const STACK_SIZE: usize = super::interp::STACK_BUDGET * 2;
/// Stacks kept for reuse on a thread.
const KEEP: usize = 16;

#[cfg(all(unix, any(target_arch = "x86_64", target_arch = "aarch64")))]
mod arch {
    // `switch(save, to, arg)`: pushes the registers a callee must preserve on the current stack, stores the stack
    // pointer in `*save`, switches to the stack at `to`, pops that side's registers and returns `arg` there.
    // `start` is where a new stack first "returns" to: it calls the entry with the `arg` of that switch.
    #[cfg(target_arch = "x86_64")]
    macro_rules! fiber_asm {
        ($p:literal) => {
            std::arch::global_asm!(
                ".text",
                concat!(".globl ", $p, "lyite_fiber_switch"),
                ".p2align 4",
                concat!($p, "lyite_fiber_switch:"),
                "push rbp",
                "push rbx",
                "push r12",
                "push r13",
                "push r14",
                "push r15",
                "mov [rdi], rsp",
                "mov rsp, rsi",
                "pop r15",
                "pop r14",
                "pop r13",
                "pop r12",
                "pop rbx",
                "pop rbp",
                "mov rax, rdx",
                "ret",
                concat!(".globl ", $p, "lyite_fiber_start"),
                ".p2align 4",
                concat!($p, "lyite_fiber_start:"),
                "mov rdi, rax",
                "call rbx",
                "ud2",
            );
        };
    }
    #[cfg(target_arch = "aarch64")]
    macro_rules! fiber_asm {
        ($p:literal) => {
            std::arch::global_asm!(
                ".text",
                concat!(".globl ", $p, "lyite_fiber_switch"),
                ".p2align 2",
                concat!($p, "lyite_fiber_switch:"),
                "sub sp, sp, #176",
                "stp x19, x20, [sp, #0]",
                "stp x21, x22, [sp, #16]",
                "stp x23, x24, [sp, #32]",
                "stp x25, x26, [sp, #48]",
                "stp x27, x28, [sp, #64]",
                "stp x29, x30, [sp, #80]",
                "stp d8, d9, [sp, #96]",
                "stp d10, d11, [sp, #112]",
                "stp d12, d13, [sp, #128]",
                "stp d14, d15, [sp, #144]",
                "mov x9, sp",
                "str x9, [x0]",
                "mov sp, x1",
                "ldp x19, x20, [sp, #0]",
                "ldp x21, x22, [sp, #16]",
                "ldp x23, x24, [sp, #32]",
                "ldp x25, x26, [sp, #48]",
                "ldp x27, x28, [sp, #64]",
                "ldp x29, x30, [sp, #80]",
                "ldp d8, d9, [sp, #96]",
                "ldp d10, d11, [sp, #112]",
                "ldp d12, d13, [sp, #128]",
                "ldp d14, d15, [sp, #144]",
                "add sp, sp, #176",
                "mov x0, x2",
                "ret",
                concat!(".globl ", $p, "lyite_fiber_start"),
                ".p2align 2",
                concat!($p, "lyite_fiber_start:"),
                "blr x19",
                "brk #1",
            );
        };
    }
    #[cfg(target_vendor = "apple")]
    fiber_asm!("_");
    #[cfg(not(target_vendor = "apple"))]
    fiber_asm!("");

    extern "C" {
        pub fn lyite_fiber_switch(save: *mut usize, to: usize, arg: usize) -> usize;
        pub fn lyite_fiber_start();
    }

    /// The stack pointer a new fiber's first switch starts from: registers laid out as `switch` pops them, with
    /// `entry` where `start` calls it and `start` as the address `switch` returns to.
    ///
    /// # Safety
    /// `top` is the 16-byte aligned end of a writable stack with room for the frame.
    pub unsafe fn prepare(top: usize, entry: usize) -> usize {
        let start = lyite_fiber_start as *const () as usize;
        #[cfg(target_arch = "x86_64")]
        {
            // r15 r14 r13 r12 rbx rbp, then the return address; `start` is entered with the stack 16-byte aligned.
            let sp = top - 72;
            let words = sp as *mut usize;
            for i in 0..9 {
                unsafe { words.add(i).write(0) };
            }
            unsafe {
                words.add(4).write(entry);
                words.add(6).write(start);
            }
            sp
        }
        #[cfg(target_arch = "aarch64")]
        {
            // x19..x28, x29 (frame) and x30 (return address), d8..d15.
            let sp = top - 176;
            let words = sp as *mut usize;
            for i in 0..22 {
                unsafe { words.add(i).write(0) };
            }
            unsafe {
                words.write(entry);
                words.add(11).write(start);
            }
            sp
        }
    }

    extern "C" {
        fn mmap(addr: *mut u8, len: usize, prot: i32, flags: i32, fd: i32, offset: i64) -> *mut u8;
        fn munmap(addr: *mut u8, len: usize) -> i32;
        fn mprotect(addr: *mut u8, len: usize, prot: i32) -> i32;
    }
    const PROT_NONE: i32 = 0;
    const PROT_READ: i32 = 1;
    const PROT_WRITE: i32 = 2;
    const MAP_PRIVATE: i32 = 2;
    #[cfg(target_vendor = "apple")]
    const MAP_ANON: i32 = 0x1000;
    #[cfg(not(target_vendor = "apple"))]
    const MAP_ANON: i32 = 0x20;
    /// Larger than any system's page, so the guard is at least one whole page wherever it runs.
    pub const GUARD: usize = 64 * 1024;

    /// Reserves `len` bytes, the lowest [`GUARD`] of them unusable, so running off the end faults.
    pub fn reserve(len: usize) -> Option<*mut u8> {
        unsafe {
            let p = mmap(
                std::ptr::null_mut(),
                len,
                PROT_READ | PROT_WRITE,
                MAP_PRIVATE | MAP_ANON,
                -1,
                0,
            );
            if p.is_null() || p as isize == -1 {
                return None;
            }
            if mprotect(p, GUARD, PROT_NONE) != 0 {
                munmap(p, len);
                return None;
            }
            Some(p)
        }
    }

    pub fn release(p: *mut u8, len: usize) {
        unsafe { munmap(p, len) };
    }
}

#[cfg(not(all(unix, any(target_arch = "x86_64", target_arch = "aarch64"))))]
mod arch {
    pub const GUARD: usize = 0;
    pub fn reserve(_: usize) -> Option<*mut u8> {
        None
    }
    pub fn release(_: *mut u8, _: usize) {}
    pub unsafe fn prepare(_: usize, _: usize) -> usize {
        0
    }
    pub unsafe fn lyite_fiber_switch(_: *mut usize, _: usize, _: usize) -> usize {
        unreachable!("no fiber is ever made here")
    }
}

/// A fiber's stack: reserved memory, the guard at its low end.
struct Stack(*mut u8);

impl Stack {
    fn take() -> Option<Stack> {
        if let Some(s) = SPARE.with(|s| s.borrow_mut().pop()) {
            return Some(s);
        }
        let s = arch::reserve(STACK_SIZE).map(Stack);
        if s.is_some() {
            RESERVED.with(|r| r.set(r.get() + 1));
        }
        s
    }

    fn top(&self) -> usize {
        // The end of the reservation, which `mmap` aligns to a page.
        self.0 as usize + STACK_SIZE
    }

    fn give_back(self) {
        let rest = SPARE.with(|s| {
            let mut s = s.borrow_mut();
            if s.len() < KEEP {
                s.push(self);
                None
            } else {
                Some(self)
            }
        });
        drop(rest);
    }
}

impl Drop for Stack {
    fn drop(&mut self) {
        arch::release(self.0, STACK_SIZE);
        let _ = RESERVED.try_with(|r| r.set(r.get() - 1));
    }
}

thread_local! {
    static SPARE: RefCell<Vec<Stack>> = const { RefCell::new(Vec::new()) };
    /// Stacks reserved on this thread and not yet released: in use or spare.
    static RESERVED: Cell<usize> = const { Cell::new(0) };
    /// Fibers of this thread whose function has started and has not ended.
    static UNFINISHED: Cell<usize> = const { Cell::new(0) };
}

/// How many fibers of this thread have started and not ended: running, or stopped part way.
pub fn unfinished() -> usize {
    UNFINISHED.with(Cell::get)
}

/// How many fiber stacks this thread holds, in use or kept for the next fiber.
pub fn stacks() -> usize {
    RESERVED.with(Cell::get)
}

type Start = Box<dyn FnOnce(Suspender)>;

struct Inner {
    /// Where the fiber stopped, while it is stopped.
    fiber_sp: usize,
    /// Where the code that resumed it continues, while it runs.
    caller_sp: usize,
    start: Option<Start>,
    finished: bool,
    stack: Option<Stack>,
    #[allow(clippy::type_complexity)]
    panic: Option<Box<dyn std::any::Any + Send>>,
}

/// A function running on its own stack: [`Fiber::resume`] runs it until it calls [`Suspender::suspend`] or ends.
pub struct Fiber(*mut Inner);

/// What the function on a fiber stops with.
#[derive(Clone, Copy)]
pub struct Suspender(*mut Inner);

impl Fiber {
    /// A fiber that will run `f`; `None` where fibers are not available or no stack could be had.
    pub fn new(f: Start) -> Option<Fiber> {
        let stack = Stack::take()?;
        let top = stack.top() & !15;
        let sp = unsafe { arch::prepare(top, entry as *const () as usize) };
        Some(Fiber(Box::into_raw(Box::new(Inner {
            fiber_sp: sp,
            caller_sp: 0,
            start: Some(f),
            finished: false,
            stack: Some(stack),
            panic: None,
        }))))
    }

    /// Whether the function has started running.
    pub fn started(&self) -> bool {
        unsafe { (*self.0).start.is_none() }
    }

    /// What the function on the fiber stops with.
    pub fn suspender(&self) -> Suspender {
        Suspender(self.0)
    }

    /// The high end of the fiber's stack, where its use starts from.
    pub fn top(&self) -> usize {
        unsafe { (*self.0).stack.as_ref().map_or(0, Stack::top) }
    }

    /// Runs the fiber until it suspends or ends; `true` once it has ended. A fiber is never resumed from inside
    /// itself, and never after it ended.
    pub fn resume(&mut self) -> bool {
        let p = self.0;
        unsafe {
            debug_assert!(!(*p).finished);
            if !self.started() {
                UNFINISHED.with(|n| n.set(n.get() + 1));
            }
            arch::lyite_fiber_switch(std::ptr::addr_of_mut!((*p).caller_sp), (*p).fiber_sp, p as usize);
            if (*p).finished {
                UNFINISHED.with(|n| n.set(n.get() - 1));
            }
            if let Some(panic) = (*p).panic.take() {
                std::panic::resume_unwind(panic);
            }
            if (*p).finished {
                if let Some(s) = (*p).stack.take() {
                    s.give_back();
                }
            }
            (*p).finished
        }
    }
}

impl Suspender {
    /// Stops the fiber; returns when it is resumed.
    pub fn suspend(self) {
        let p = self.0;
        unsafe {
            arch::lyite_fiber_switch(std::ptr::addr_of_mut!((*p).fiber_sp), (*p).caller_sp, 0);
        }
    }
}

/// The first thing a fiber runs: its function, then a last switch back that never returns.
unsafe extern "C" fn entry(p: *mut Inner) {
    unsafe {
        if let Some(f) = (*p).start.take() {
            let s = Suspender(p);
            if let Err(panic) = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || f(s))) {
                (*p).panic = Some(panic);
            }
        }
        (*p).finished = true;
        arch::lyite_fiber_switch(std::ptr::addr_of_mut!((*p).fiber_sp), (*p).caller_sp, 0);
    }
    std::process::abort();
}

impl Drop for Fiber {
    fn drop(&mut self) {
        // A fiber dropped while stopped is never continued: what its stack holds is not dropped, only the memory
        // is kept for another fiber. A function that never started is dropped as a value.
        let inner = unsafe { Box::from_raw(self.0) };
        if inner.start.is_none() && !inner.finished {
            let _ = UNFINISHED.try_with(|n| n.set(n.get() - 1));
        }
        let Inner { start, stack, .. } = *inner;
        drop(start);
        if let Some(s) = stack {
            s.give_back();
        }
    }
}
