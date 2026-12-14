//! A register machine for function bodies, on unless `LYITE_VM=0`; the compiled closures (`compile`) run them
//! when it is off, and run what it has no instruction for.
//!
//! A function's names that nothing but its own body can see live in registers of a frame on one stack, instead of
//! in a scope made for each call: reading one is reading a slot, and a call that keeps no closure makes no scope at
//! all. Each place in the body that reads a property keeps what it found the last time (`PropCache`), keyed by the
//! shape of the object. What the machine has no instruction for runs as the compiled closures run it, inside the
//! same call: those parts, and the functions written in the body, see the names they use in the function's scope,
//! as they always did (`plan`).

mod emit;
mod free;
mod plan;
mod run;

use crate::logic::jstr::Str;
use crate::logic::sealed::Shared;
use std::cell::{Cell, OnceCell};

pub use plan::{enabled, plan, Plan};

use super::compile::{Bind, Ex, NativeSite, St, StaticSite};
use super::interp::{Ctl, Cx, Interp, R};
use super::ir::{Func, OpCode, Pat, E};
use super::value::{Closure, Kind, Layout, PropCache, Resolved, Scope, O, V};

/// A register.
pub(crate) type Reg = u16;

/// No place to jump to.
pub(crate) const NONE: u32 = u32::MAX;

/// What an instruction names besides registers, by its place in [`Code::k`].
pub(crate) enum K {
    Val(V),
    /// A property name written in the code, and what the place found the last time. Boxed: the cache is most of
    /// a constant's size, and without it every other constant of a function is a third as large.
    Key(Box<KeyCache>),
    /// A method called by name: what the place found the last time, and the object's node for an error.
    Method(Box<Method>),
    /// A variable kept in a scope: its node and where the loader found it.
    Var(&'static E, &'static Str, &'static Resolved),
    /// A declaration of a name kept in a scope.
    Decl(&'static Pat),
    /// A module value: its place once known, and its id.
    Ref(&'static OnceCell<usize>, &'static str),
    Name(&'static Str),
    /// A name asked about with `typeof`, and where the loader found it, if it did.
    TypeName(&'static Str, &'static OnceCell<Resolved>),
    Func(&'static crate::logic::sealed::Shared<Func>),
    /// A binary operator: what it computes, and its text for the general case.
    BinOp(OpCode, &'static str),
    /// A node for an error message, or the place an assignment writes.
    Node(&'static E),
    /// The keys of an object literal, and the shape every object made there has.
    /// Boxed, as `Key` is: in place it would make every constant larger.
    Shape(Box<ShapeK>),
    /// The parts of a template literal, a text or a value from the next register, and the length of the texts.
    Tpl(Box<[Option<&'static str>]>, usize),
    Ex(Ex),
    /// A pattern the machine binds itself, into registers.
    Pat(&'static Pat),
    St(St),
    Bind(Bind),
    Try(Guard),
}

/// Where the parts of a `try` are: the handler with the register its error goes to, the `finally`, and what follows.
pub(crate) struct Guard {
    pub catch: Option<(u32, Option<Reg>)>,
    pub fin: Option<u32>,
    pub after: u32,
}

/// How a run of instructions ended: with a `return`, or at the end of the part of a `try` it was made for.
pub(crate) enum Exit {
    Ret(V),
    Done,
}

/// The keys of an object literal, and the shape every object made there has, once worked out.
pub(crate) type ShapeK = (Box<[Str]>, OnceCell<Option<super::sealed::Shared<super::props::Shape>>>);

/// A property name written in the code and the cache of the place that reads it.
pub(crate) struct KeyCache {
    pub name: Str,
    pub cache: PropCache,
}

pub(crate) struct Method {
    pub key: Str,
    pub cache: PropCache,
    pub site: NativeSite,
    pub statics: StaticSite,
    pub obj: &'static E,
}

/// One instruction. Registers are numbered within the frame of the call; a jump names an instruction.
#[derive(Clone, Copy)]
pub(crate) enum I {
    Undef(Reg),
    Val(Reg, u32),
    Move(Reg, Reg),
    This(Reg),
    /// A variable kept in a scope.
    Var(Reg, u32),
    SetVar(u32, Reg),
    /// The declaration of a name kept in a scope: its first value.
    Decl(u32, Reg),
    /// An assignment to a name no scope was found for.
    AssignTo(u32, Reg),
    Ref(Reg, u32),
    Global(Reg, u32),
    Host(Reg, u32),
    React(Reg, u32),
    Get(Reg, Reg, u32),
    GetIdx(Reg, Reg, Reg),
    Set(Reg, u32, Reg),
    SetIdx(Reg, Reg, Reg),
    /// A call of a value, with `this` undefined; the arguments are `n` registers from `args`.
    Call {
        dst: Reg,
        f: Reg,
        args: Reg,
        n: u16,
    },
    /// The method `obj` has under a name written in the code, into `f` (a built-in one is noted beside `f`, for
    /// `CallM`);
    /// with `exit`, one that is `null` or `undefined` jumps there instead.
    Lookup {
        f: Reg,
        obj: Reg,
        site: u32,
        exit: u32,
    },
    /// The same with a computed name.
    LookupIdx {
        f: Reg,
        obj: Reg,
        key: Reg,
        exit: u32,
        node: u32,
    },
    /// A call whose arguments are the items of the array in `list` (some of them spread): of the method a `Lookup`
    /// into `f` found on `obj` when `method` is set, else of a value.
    CallA {
        dst: Reg,
        f: Reg,
        obj: Reg,
        list: Reg,
        method: bool,
    },
    /// `new` with the items of the array in `list` as the arguments.
    NewA {
        dst: Reg,
        f: Reg,
        list: Reg,
    },
    /// An empty array being made, for a list with a spread in it.
    NewArr(Reg),
    /// A value added to the array being made.
    Push(Reg, Reg),
    /// `...v` added to the array being made.
    SpreadArr(Reg, Reg),
    /// An element being made: its props object and its key (`null` until one is given).
    ElInit(Reg, Reg),
    /// An attribute written in the code: the props object, the key, the name's place, the value.
    ElProp(Reg, Reg, u32, Reg),
    /// An attribute whose name is computed.
    ElPropIdx(Reg, Reg, Reg, Reg),
    /// `{...v}` among the attributes.
    ElSpread(Reg, Reg, Reg),
    /// The element: into the first, its type, props and key, and its children (in `n` registers from `args`, or in
    /// the array in `args` when `list` is set).
    ElMake {
        dst: Reg,
        ty: Reg,
        props: Reg,
        args: Reg,
        n: u16,
        list: bool,
    },
    /// The register's value made a property key, where a computed key is worked out before the value after it.
    ToKey(Reg),
    /// A key written into an object being made, its name computed.
    PutIdx(Reg, Reg, Reg),
    /// A getter (or a setter) written into an object being made: the object, the name, the function, whether it
    /// gets.
    Accessor(Reg, Reg, Reg, bool),
    /// `delete o[k]`.
    Delete(Reg, Reg, Reg),
    /// A call of the method a `Lookup` into `f` found, on `obj`.
    CallM {
        dst: Reg,
        f: Reg,
        obj: Reg,
        args: Reg,
        n: u16,
    },
    New {
        dst: Reg,
        f: Reg,
        args: Reg,
        n: u16,
    },
    /// A callee that is not a function fails before its arguments are evaluated.
    CheckFn(Reg, u32),
    CheckCtor(Reg, u32),
    Bin(Reg, Reg, Reg, u32),
    Add(Reg, Reg, Reg, u32),
    Sub(Reg, Reg, Reg, u32),
    Lt(Reg, Reg, Reg, u32),
    Gt(Reg, Reg, Reg, u32),
    Le(Reg, Reg, Reg, u32),
    Ge(Reg, Reg, Reg, u32),
    StrictEq(Reg, Reg, Reg),
    StrictNe(Reg, Reg, Reg),
    /// `StrictEq` and `StrictNe` against a constant of the function.
    StrictEqK(Reg, Reg, u32),
    StrictNeK(Reg, Reg, u32),
    Not(Reg, Reg),
    Neg(Reg, Reg),
    Plus(Reg, Reg),
    BitNot(Reg, Reg),
    TypeOf(Reg, Reg),
    /// `typeof` of a name kept in a scope, or of one never declared, which does not fail.
    TypeOfVar(Reg, u32),
    /// `++`/`--` of a register: the value it gives, the register, whether it adds, whether it gives the new value.
    Step(Reg, Reg, bool, bool),
    /// `++`/`--` of a name kept in a scope, with the update's node.
    StepVar(Reg, u32, bool, bool, u32),
    /// `for (… in v)`: the keys to visit, from `v`, into three registers from the first: the value, its keys (an
    /// array) and the place of the next one.
    ForInInit(Reg, Reg),
    /// The next key of a `for…in` whose registers start at the first, still there to be visited, into the second;
    /// when there is none, jumps to the third.
    ForInNext(Reg, Reg, u32),
    /// `for (… of v)`: the iterator over `v`, kept on the frame's stack of them.
    ForOfInit(Reg),
    /// The next value of the innermost iterator into the register; when there is none, the iterator is dropped and
    /// it jumps.
    ForOfNext(Reg, u32),
    /// The innermost iterator, left before it ran out (`break`): closed and dropped.
    ForOfEnd,
    /// A `try`: what runs from the next instruction to its `TryEnd` is guarded as the entry says.
    Try(u32),
    TryEnd,
    CatchEnd,
    FinallyEnd,
    Jmp(u32),
    JmpT(Reg, u32),
    JmpF(Reg, u32),
    /// Jumps when two registers are (`JmpEq`) or are not (`JmpNe`) strictly equal; the `K` forms compare with a
    /// constant of the function. What a `===` or `!==` that only decides a branch comes to.
    JmpEq(Reg, Reg, u32),
    JmpNe(Reg, Reg, u32),
    JmpEqK(Reg, u32, u32),
    JmpNeK(Reg, u32, u32),
    JmpNullish(Reg, u32),
    JmpNotNullish(Reg, u32),
    /// Jumps when the register is not `undefined`: a parameter that was given.
    JmpDef(Reg, u32),
    Closure(Reg, u32),
    Arr(Reg, Reg, u16),
    /// An object with the keys of a shape, its values in `n` registers.
    Obj(Reg, u32, Reg, u16),
    NewObj(Reg),
    /// A key written into an object being made.
    Put(Reg, u32, Reg),
    /// `...v` into an object being made, with room for so many keys after.
    Spread(Reg, Reg, u16),
    Tpl(Reg, u32, Reg),
    Ex(Reg, u32),
    St(u32),
    Bind(u32, Reg),
    /// The value in the register bound to a pattern whose names are registers.
    BindRegs(u32, Reg),
    Ret(Reg),
    RetUndef,
    Throw(Reg),
    /// A name read before its declaration has run.
    Tdz(u32),
}

/// A function made ready for the machine.
pub(crate) struct Code {
    pub ins: Box<[I]>,
    pub k: Box<[K]>,
    /// How many registers a frame has.
    pub regs: u32,
    /// How many arguments go to registers of their own place (the rest parameter's not counted).
    pub params: u32,
    /// The register of the rest parameter's array.
    pub rest: Option<u32>,
    /// The layout of the scope a call makes for the names kept in one; `None` when the function keeps none.
    pub layout: Option<crate::logic::sealed::Shared<Layout>>,
    /// The scope of a call that returned with nothing keeping it, for the next call.
    pub spare: Cell<Option<Shared<Scope>>>,
}

/// Whether the machine runs `func`: it is laid out first, which decides.
#[inline]
pub fn runs(func: &Func) -> bool {
    func.vm.get().is_some()
        || enabled() && {
            func.layout();
            func.vm.get().is_some()
        }
}

/// What a `Lookup` found that is not a value in its register: a built-in method by name, with its family when the
/// place knows it. Kept beside the register, in a stack of its own.
#[derive(Clone, Copy)]
pub(crate) enum Pending {
    Value,
    Native(&'static str),
    Known(super::builtins::Group, &'static str),
}

/// Emits the machine code of `func` now, if the machine runs it, rather than at its first call.
pub(crate) fn prepare(func: &Func) {
    if let Some(plan) = func.vm.get() {
        plan.code.get_or_init(|| Box::new(emit::code(func, plan)));
    }
}

/// A call of `clo`, which the machine runs, with its arguments (taken from the list).
pub(crate) fn invoke(it: &Interp<'_>, clo: &Closure, this: V, args: &mut [V]) -> R<V> {
    let plan = clo.func.vm.get().expect("a function the machine runs");
    let code = plan.code.get_or_init(|| Box::new(emit::code(&clo.func, plan)));
    let _depth = it.enter()?;
    let frame = Frame::push(it, code.regs as usize)?;
    let regs = frame.base;
    let np = code.params as usize;
    // SAFETY: `params <= regs`, inside the frame, whose registers are all `undefined`: swapping moves each argument
    // in and leaves `undefined` where it was.
    unsafe { std::ptr::swap_nonoverlapping(args.as_mut_ptr(), regs, np.min(args.len())) };
    if let Some(r) = code.rest {
        let rest: Vec<V> = args
            .iter_mut()
            .skip(np)
            .map(|a| std::mem::replace(a, V::Undef))
            .collect();
        // SAFETY: the rest register is inside the frame.
        unsafe { *regs.add(r as usize) = V::Obj(O::new(Kind::Array(rest), None)) };
    }
    let scope = match &code.layout {
        Some(l) => match crate::logic::spare_take(&code.spare) {
            Some(s) => Scope::reuse(s, &clo.env),
            None => Scope::with_layout(&clo.env, l),
        },
        None => clo.env.clone(),
    };
    let cx = Cx {
        scope,
        this: match &clo.this {
            Some(t) => t.clone(),
            None => this,
        },
        home: clo.home.clone(),
        class: None,
    };
    let result = run::run(it, code, &cx, regs, frame.pend);
    drop(frame);
    if code.layout.is_some() {
        if let Some(s) = Scope::recycle(cx.scope) {
            crate::logic::spare_put(&code.spare, s);
        }
    }
    result
}

/// The stack the frames' registers are on: made once, never moved, so a frame's registers stay where they are
/// while calls above it come and go. Every slot below `high` holds a value; those above `top` are `undefined`.
struct Stack {
    base: Cell<*mut V>,
    /// Beside each register, what a `Lookup` into it found.
    pend: Cell<*mut Pending>,
    top: Cell<usize>,
    high: Cell<usize>,
    /// Whether the stacks are a reservation from the system rather than allocations.
    reserved: Cell<bool>,
}

/// How many registers the stack holds; a deeper program stops with "Maximum call stack size exceeded".
const STACK: usize = 1 << 18;

/// The bytes of one reservation holding both stacks: the registers, then what each one's `Lookup` found.
const STACK_BYTES: usize = STACK * (std::mem::size_of::<V>() + std::mem::size_of::<Pending>());

impl Stack {
    /// Reserves both stacks. Reserved from the system, a page is memory only once a call reaches it: a render uses a
    /// few hundred registers of the quarter million, and the rest is neither memory nor counted against the
    /// process's limit. Where the system cannot reserve, they are allocated, and count in full.
    #[cold]
    fn make(&self) {
        const { assert!(std::mem::align_of::<Pending>() <= std::mem::align_of::<V>()) };
        match crate::alloc::reserve_pages(STACK_BYTES) {
            Some(p) => {
                self.base.set(p as *mut V);
                // SAFETY: inside the reservation, which holds `STACK` of each; `V` is aligned at least as `Pending`.
                self.pend
                    .set(unsafe { p.add(STACK * std::mem::size_of::<V>()) } as *mut Pending);
                self.reserved.set(true);
            }
            None => {
                let mut v: Vec<V> = Vec::with_capacity(STACK);
                self.base.set(v.as_mut_ptr());
                std::mem::forget(v);
                let mut p: Vec<Pending> = Vec::with_capacity(STACK);
                self.pend.set(p.as_mut_ptr());
                std::mem::forget(p);
            }
        }
    }
}

impl Drop for Stack {
    /// When the thread ends: the values its registers still hold, then the stacks themselves.
    fn drop(&mut self) {
        let base = self.base.get();
        if base.is_null() {
            return;
        }
        for i in 0..self.high.get() {
            // SAFETY: every slot below `high` holds a value, dropped once here.
            unsafe { std::ptr::drop_in_place(base.add(i)) };
        }
        if self.reserved.get() {
            // SAFETY: the reservation `make` took, of that size; no frame is left to use it.
            unsafe { crate::alloc::release_pages(base as *mut u8, STACK_BYTES) };
        } else {
            // SAFETY: the allocations `make` made and forgot, with their capacities; the values were dropped above.
            unsafe {
                drop(Vec::from_raw_parts(base, 0, STACK));
                drop(Vec::from_raw_parts(self.pend.get(), 0, STACK));
            }
        }
    }
}

thread_local! {
    static FRAMES: Stack = const {
        Stack {
            base: Cell::new(std::ptr::null_mut()),
            pend: Cell::new(std::ptr::null_mut()),
            top: Cell::new(0),
            high: Cell::new(0),
            reserved: Cell::new(false),
        }
    };
}

/// The registers of one call; given back, emptied, when it ends.
struct Frame {
    base: *mut V,
    pend: *mut Pending,
    at: usize,
    n: usize,
}

impl Frame {
    #[inline]
    fn push(it: &Interp<'_>, n: usize) -> R<Frame> {
        FRAMES.with(|s| {
            if s.base.get().is_null() {
                s.make();
            }
            let at = s.top.get();
            if at + n > STACK {
                return Err(Ctl::Throw(it.error("RangeError", "Maximum call stack size exceeded")));
            }
            let base = s.base.get();
            let high = s.high.get();
            if at + n > high {
                for i in high..at + n {
                    // SAFETY: inside the allocation, and not yet holding a value.
                    unsafe { base.add(i).write(V::Undef) };
                }
                s.high.set(at + n);
            }
            s.top.set(at + n);
            // SAFETY: `at <= STACK`.
            Ok(Frame {
                base: unsafe { base.add(at) },
                pend: unsafe { s.pend.get().add(at) },
                at,
                n,
            })
        })
    }
}

impl Drop for Frame {
    #[inline]
    fn drop(&mut self) {
        for i in 0..self.n {
            // SAFETY: the frame's own registers.
            unsafe { *self.base.add(i) = V::Undef };
        }
        FRAMES.with(|s| s.top.set(self.at));
    }
}

#[cfg(test)]
mod size {
    #[test]
    fn a_constant_is_small() {
        // Every constant of every function a program runs: a cache kept in place made each one 96 bytes.
        assert!(
            std::mem::size_of::<super::K>() <= 32,
            "{}",
            std::mem::size_of::<super::K>()
        );
    }
}
