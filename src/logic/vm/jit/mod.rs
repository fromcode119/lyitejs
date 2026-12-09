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
//! `LYITE_JIT_MAX` is the most machine code one thread may hold, in bytes.

use std::cell::Cell;

#[cfg(feature = "jit")]
mod analysis;
#[cfg(feature = "jit")]
mod lower;

use super::Code;
use crate::logic::value::V;

/// A compiled loop: given the frame's registers, runs it from its header and returns the instruction to go on at,
/// or [`NO_ENTRY`] when a register did not hold what the loop was compiled for (nothing was run).
pub(crate) type Entry = unsafe extern "C" fn(*mut V) -> u32;

pub(crate) const NO_ENTRY: u32 = u32::MAX;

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
}

impl Slot {
    pub(crate) fn new(at: usize) -> Slot {
        Slot {
            at: at as u32,
            n: Cell::new(0),
            entry: Cell::new(None),
            misses: Cell::new(0),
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
/// registers at `regs`. Returns where to go on if the loop ran in machine code.
#[inline]
pub(crate) fn back(code: &Code, id: u32, head: u32, regs: *mut V) -> Option<u32> {
    let slot = unsafe { code.loops.get_unchecked(id as usize) };
    if let Some(f) = slot.entry.get() {
        // SAFETY: compiled for this code's registers, which `regs` are.
        let next = unsafe { f(regs) };
        if next != NO_ENTRY {
            return Some(next);
        }
        let m = slot.misses.get() + 1;
        slot.misses.set(m);
        if m >= MISSES {
            slot.entry.set(None);
            slot.n.set(u32::MAX);
        }
        return None;
    }
    let n = slot.n.get();
    if n == u32::MAX {
        return None;
    }
    let limit = match mode() {
        Mode::After(limit) => limit,
        Mode::Fault => &0,
        Mode::Off => {
            slot.n.set(u32::MAX);
            return None;
        }
    };
    if n < *limit {
        slot.n.set(n + 1);
        return None;
    }
    slot.n.set(u32::MAX);
    #[cfg(feature = "jit")]
    {
        if let Some(f) = lower::compile(
            code,
            head as usize,
            slot.at as usize,
            regs,
            matches!(mode(), Mode::Fault),
        ) {
            slot.entry.set(Some(f));
            slot.n.set(0);
            // SAFETY: as above.
            let next = unsafe { f(regs) };
            if next != NO_ENTRY {
                return Some(next);
            }
        }
    }
    let _ = head;
    None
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
