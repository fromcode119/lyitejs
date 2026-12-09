//! The machine-code tier: a loop the machine has run many times is compiled to native code, keeping the
//! numbers in processor registers instead of in the frame.
//!
//! What it takes is a loop whose every instruction is one of the few it knows (numbers, booleans, moves, jumps):
//! the loop is compiled for the types its registers hold at that moment, and entered only while they still hold
//! them (one tag compare per register). Nothing inside it can fail, so there is nothing to deoptimise from: it
//! runs until it leaves the loop, writes the registers it changed back to the frame as the machine keeps them,
//! and the machine goes on from the instruction it names. A loop that has an instruction it does not know stays
//! with the machine, as it was.
//!
//! `LYITE_JIT=0` turns the tier off, `LYITE_JIT=all` compiles every loop that has a back edge on its first one
//! (what the tests run to prove it), and a number is how many times a loop goes round before it is compiled.
//! `LYITE_JIT_MAX` is the most machine code one thread may hold, in bytes. `LYITE_JIT_MIXED=1` also compiles loops that are not
//! all numbers, and `LYITE_JIT_FN=1` whole functions by their calls (both off: see `mixed` and `functions`).

use std::cell::Cell;

#[cfg(feature = "jit")]
mod analysis;
#[cfg(feature = "jit")]
mod lower;
#[cfg(feature = "jit")]
mod tmpl;

use super::{Code, Exit, Pending};
use crate::logic::interp::{Cx, Interp, R};
use crate::logic::value::V;

/// A compiled loop: given the frame's registers and the way back into the machine (see [`Env`]), runs it from its
/// header and returns the instruction to go on at, or [`NO_ENTRY`] when a register did not hold what the loop was
/// compiled for (nothing was run), or [`FINISH`] or [`PANIC`] when the machine ended the call from inside it.
pub(crate) type Entry = unsafe extern "C" fn(*mut V, *mut Env<'static>) -> u32;

pub(crate) const NO_ENTRY: u32 = u32::MAX;

/// The loop's last instruction run by the machine ended the call (a `return`, an error): see [`finish`].
pub(crate) const FINISH: u32 = u32::MAX - 1;

/// The machine panicked inside an instruction the loop handed to it; the panic goes on once the loop has left.
pub(crate) const PANIC: u32 = u32::MAX - 2;

/// What compiled code calls to have the machine run one instruction it does not compile: the instruction's place
/// in, the place of the next one (or [`FINISH`], [`PANIC`]) out.
#[repr(C)]
pub(crate) struct Env<'a> {
    /// What a compiled `return` leaves for the caller (at offset 0, where the code writes it).
    pub ret: V,
    pub step: &'a mut dyn FnMut(u32) -> u32,
    /// Runs a read or a write of a property the way the machine does when its cache holds the place, and says
    /// whether it did (so nothing is left for `step` to do).
    pub quick: &'a mut dyn FnMut(u32) -> u32,
}

/// The compiled code ended the call with a `return`: the value is in [`Env::ret`].
pub(crate) const RET: u32 = u32::MAX - 3;

thread_local! {
    /// How the call ended, when a loop returned [`FINISH`].
    static OUT: std::cell::RefCell<Option<R<Exit>>> = const { std::cell::RefCell::new(None) };
}

/// How the call ended, after a loop returned [`FINISH`].
pub(crate) fn finish() -> R<Exit> {
    OUT.with(|o| o.borrow_mut().take())
        .expect("a call that ended inside a loop")
}

/// How many times a loop goes round before it is compiled, unless `LYITE_JIT` says.
const AFTER: u32 = 64;

/// How many times a compiled loop may find its registers holding something else before it is given up.
const MISSES: u32 = 8;

/// The default cap on machine code per thread.
#[cfg(feature = "jit")]
const MAX_CODE: usize = 4 << 20;

/// What the machine knows about one back edge of a function.
pub(crate) struct Slot {
    /// The instruction the back edge is.
    #[cfg_attr(not(feature = "jit"), allow(dead_code))]
    at: u32,
    /// Round trips so far, or `u32::MAX` once the loop is given up.
    n: Cell<u32>,
    entry: Cell<Option<Entry>>,
    misses: Cell<u32>,
    /// Whether the loop calls back into the machine, which then has to be given the way.
    calls: Cell<bool>,
}

impl Slot {
    pub(crate) fn new(at: usize) -> Slot {
        Slot {
            at: at as u32,
            n: Cell::new(0),
            entry: Cell::new(None),
            misses: Cell::new(0),
            calls: Cell::new(false),
        }
    }
}

enum Mode {
    Off,
    After(u32),
    /// `LYITE_JIT=fault`: every compile panics inside the code generator, which the tests use to see that the
    /// process, the output and the machine go on.
    Fault,
}

fn mode() -> &'static Mode {
    static MODE: std::sync::OnceLock<Mode> = std::sync::OnceLock::new();
    MODE.get_or_init(|| {
        if !cfg!(feature = "jit") {
            return Mode::Off;
        }
        match std::env::var("LYITE_JIT").as_deref() {
            Ok("0") => Mode::Off,
            Ok("all") => Mode::After(0),
            Ok("fault") => Mode::Fault,
            Ok(n) => Mode::After(n.parse().unwrap_or(AFTER)),
            Err(_) => Mode::After(AFTER),
        }
    })
}

/// A back edge of `code`, number `id`, whose loop starts at instruction `head`, was just taken, with the frame's
/// registers at `regs`. Returns where to go on: `head` when the loop did not run in machine code, [`FINISH`] when
/// the call ended in it.
#[inline]
#[allow(clippy::too_many_arguments)]
pub(crate) fn back(
    it: &Interp<'_>,
    code: &Code,
    cx: &Cx,
    regs: *mut V,
    pend: *mut Pending,
    live: &mut super::run::Live,
    id: u32,
    head: u32,
) -> u32 {
    let slot = unsafe { code.loops.get_unchecked(id as usize) };
    if let Some(f) = slot.entry.get() {
        let next = run_loop(slot, f, it, code, cx, regs, pend, live);
        if next != NO_ENTRY {
            return next;
        }
        let m = slot.misses.get() + 1;
        slot.misses.set(m);
        if m >= MISSES {
            slot.entry.set(None);
            slot.n.set(u32::MAX);
        }
        return head;
    }
    let n = slot.n.get();
    if n == u32::MAX {
        return head;
    }
    let limit = match mode() {
        Mode::After(limit) => limit,
        Mode::Fault => &0,
        Mode::Off => {
            slot.n.set(u32::MAX);
            return head;
        }
    };
    if n < *limit {
        slot.n.set(n + 1);
        return head;
    }
    compile_and_run(slot, code, it, cx, regs, pend, live, head)
}

#[cold]
#[inline(never)]
#[allow(clippy::too_many_arguments)]
fn compile_and_run(
    slot: &Slot,
    code: &Code,
    it: &Interp<'_>,
    cx: &Cx,
    regs: *mut V,
    pend: *mut Pending,
    live: &mut super::run::Live,
    head: u32,
) -> u32 {
    slot.n.set(u32::MAX);
    #[cfg(feature = "jit")]
    {
        if let Some((f, calls)) = lower::compile(
            code,
            head as usize,
            slot.at as usize,
            regs,
            matches!(mode(), Mode::Fault),
        ) {
            slot.entry.set(Some(f));
            slot.calls.set(calls);
            slot.n.set(0);
            let next = run_loop(slot, f, it, code, cx, regs, pend, live);
            if next != NO_ENTRY {
                return next;
            }
        }
    }
    let _ = (it, cx, pend, live, code, regs);
    head
}

/// Runs the compiled loop `f` on the frame at `regs`; if the call ended in it, how is kept for [`finish`].
#[inline]
#[allow(clippy::too_many_arguments)]
fn run_loop(
    slot: &Slot,
    f: Entry,
    it: &Interp<'_>,
    code: &Code,
    cx: &Cx,
    regs: *mut V,
    pend: *mut Pending,
    live: &mut super::run::Live,
) -> u32 {
    let mut out = None;
    let next = run(slot, f, it, code, cx, regs, pend, live, &mut out);
    if next == FINISH {
        OUT.with(|o| *o.borrow_mut() = out);
    }
    next
}

/// Runs the compiled code `f` on the frame at `regs`.
#[inline]
#[allow(clippy::too_many_arguments)]
fn run(
    slot: &Slot,
    f: Entry,
    it: &Interp<'_>,
    code: &Code,
    cx: &Cx,
    regs: *mut V,
    pend: *mut Pending,
    live: &mut super::run::Live,
    out: &mut Option<R<Exit>>,
) -> u32 {
    if !slot.calls.get() {
        // SAFETY: compiled for this code's registers, which `regs` are; it never calls back.
        return unsafe { f(regs, std::ptr::null_mut()) };
    }
    let mut result: Option<R<Exit>> = None;
    let mut panicked: Option<Box<dyn std::any::Any + Send>> = None;
    let mut step = |pc: u32| -> u32 {
        let ran = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            super::run::step(it, code, cx, regs, pend, pc as usize, live)
        }));
        match ran {
            Ok(Ok(Exit::Next(n))) => n as u32,
            Ok(other) => {
                result = Some(other);
                FINISH
            }
            Err(p) => {
                panicked = Some(p);
                PANIC
            }
        }
    };
    let mut quick = |pc: u32| -> u32 { super::run::quick(it, code, regs, pc as usize) as u32 };
    let mut env = Env {
        ret: V::Undef,
        step: &mut step,
        quick: &mut quick,
    };
    // SAFETY: as above; `env` outlives the call.
    let next = unsafe { f(regs, std::ptr::from_mut(&mut env).cast()) };
    let ret = std::mem::replace(&mut env.ret, V::Undef);
    match next {
        FINISH => {
            *out = result.take();
            FINISH
        }
        RET => {
            *out = Some(Ok(Exit::Ret(ret)));
            FINISH
        }
        PANIC => std::panic::resume_unwind(panicked.take().expect("a panic")),
        n => n,
    }
}

/// Whether a loop that is not all numbers is compiled too (`LYITE_JIT_MIXED=1`). It is not by default: on the micro
/// programs it is faster (property reads and writes 1.4x), on a page 5% slower, because the loops of a page are
/// mostly calls and string work, which the machine still runs one instruction at a time from the compiled code.
#[cfg(feature = "jit")]
fn mixed() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("LYITE_JIT_MIXED").as_deref() == Ok("1"))
}

/// Whether whole functions are compiled (`LYITE_JIT_FN=1`): measured on the micro programs and on a page, they cost
/// more per call than the machine's own run of a short function, so they are not by default.
fn functions() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("LYITE_JIT_FN").as_deref() == Ok("1"))
}

/// A call of `code`, number of its frame's registers at `regs`: the function as a whole in machine code, once it
/// has been called enough times. `None` while it is not (the machine runs it); otherwise how the call ended.
#[inline]
pub(crate) fn call(
    it: &Interp<'_>,
    code: &Code,
    cx: &Cx,
    regs: *mut V,
    pend: *mut Pending,
    live: &mut super::run::Live,
) -> Option<R<Exit>> {
    let slot = &code.whole;
    if !functions() {
        return None;
    }
    let n = match slot.entry.get() {
        Some(f) => {
            let mut out = None;
            let next = run(slot, f, it, code, cx, regs, pend, live, &mut out);
            debug_assert_eq!(next, FINISH);
            return out;
        }
        None => slot.n.get(),
    };
    if n == u32::MAX {
        return None;
    }
    let limit = match mode() {
        Mode::After(limit) => *limit,
        Mode::Fault => 0,
        Mode::Off => {
            slot.n.set(u32::MAX);
            return None;
        }
    };
    if n < limit {
        slot.n.set(n + 1);
        return None;
    }
    compile_whole(slot, code, it, cx, regs, pend, live)
}

#[cold]
#[inline(never)]
fn compile_whole(
    slot: &Slot,
    code: &Code,
    it: &Interp<'_>,
    cx: &Cx,
    regs: *mut V,
    pend: *mut Pending,
    live: &mut super::run::Live,
) -> Option<R<Exit>> {
    slot.n.set(u32::MAX);
    #[cfg(feature = "jit")]
    {
        let f = lower::compile_whole(code, matches!(mode(), Mode::Fault))?;
        slot.entry.set(Some(f));
        slot.calls.set(true);
        slot.n.set(0);
        let mut out = None;
        let next = run(slot, f, it, code, cx, regs, pend, live, &mut out);
        debug_assert_eq!(next, FINISH);
        return out;
    }
    #[allow(unreachable_code)]
    {
        let _ = (code, it, cx, regs, pend, live);
        None
    }
}

/// What the tier holds on this thread: loops compiled, loops refused, bytes of machine code.
#[derive(Clone, Copy, Default, Debug)]
pub struct Stats {
    pub compiled: u32,
    pub refused: u32,
    pub bytes: usize,
}

/// The tier's totals for this thread.
pub fn stats() -> Stats {
    #[cfg(feature = "jit")]
    {
        lower::stats()
    }
    #[cfg(not(feature = "jit"))]
    {
        Stats::default()
    }
}
