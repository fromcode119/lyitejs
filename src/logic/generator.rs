//! Generators, `async` generators and the iterator helpers, run on fibers (see `fiber.rs`).
//!
//! Calling a generator function binds its parameters, as any call does, and makes the generator object; the body
//! has not started. `next()` switches to the body's fiber, which runs until a `yield` switches back with a value,
//! or until the body ends. `return(v)` continues the body as if the `yield` it stopped at were `return v` (its
//! `finally` blocks run), `throw(e)` as if it threw `e`. The interpreter itself is unchanged: a `yield` is an
//! expression that switches stacks, so it can stand anywhere an expression can.
//!
//! An `async` generator's `next()` answers a promise. Its body runs as far as it can at once, as an `async`
//! function's does here; requests made while it runs (by the body itself) wait their turn, as JavaScript queues them.

use super::sealed::Shared;
use crate::logic::jstr::Str;
use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::rc::Rc;

use super::collection::Part;
use super::fiber::{Fiber, Suspender};
use super::interp::{Ctl, Cx, Interp, R};
use super::intrinsics::{put, FIXED, META, METHOD};
use super::ir::E;
use super::value::{Closure, Kind, Scope, Slot, NO_CONFIG, NO_ENUM, NO_WRITE, O, V};

/// A `Symbol.toStringTag` or a `constructor` link between the generator intrinsics: configurable only.
const TAG: u8 = NO_ENUM | NO_WRITE;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum State {
    Start,
    Suspended,
    Running,
    Done,
}

/// Which `next` a generator object answers to: a generator's, an `async` generator's, or an iterator helper's.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Brand {
    Sync,
    Async,
    /// An iterator helper (`Iterator.prototype.map`, …).
    Helper,
    /// The wrapper `Iterator.from` makes around an iterator that does not inherit from `Iterator.prototype`.
    Wrap,
    /// An iterator over a built-in list (an array's, a string's), made where an iterator object is needed.
    List,
}

/// How a stopped body is continued: as if its `yield` gave a value, threw, or returned.
pub enum Resume {
    Next(V),
    Throw(V),
    Return(V),
    /// Nothing reaches the generator any more: its stopped body unwinds (see [`Ctl::Abandon`]).
    Abandon,
}

/// What a body stopped with.
enum Out {
    /// `yield v`: `next()` answers `{ value: v, done: false }`.
    Yield(V),
    /// A step of `yield*`, whose result object `next()` answers as the inner iterator gave it.
    Raw(V),
    /// An `async` generator's body awaits: it continues when the promise settles.
    Await,
    /// The body ended: its return value, or what it threw.
    Done(R<V>),
}

pub struct Gen {
    state: Cell<State>,
    pub brand: Brand,
    fiber: RefCell<Option<Fiber>>,
    suspender: Cell<Option<Suspender>>,
    input: RefCell<Option<Resume>>,
    output: RefCell<Option<Out>>,
    /// Call levels the body had entered when it stopped, counted again while it runs.
    depth: Cell<usize>,
    /// The interpreter the body runs in: a generator is only ever continued by it.
    world: usize,
    /// What the collector must reach while the body is stopped: the scope of the call and its `this`.
    scope: Option<Shared<Scope>>,
    roots: RefCell<Vec<V>>,
    /// For an iterator helper, the iterator it reads: `return()` before the first `next()` closes it.
    underlying: Option<V>,
    /// An `async` generator's requests not answered yet, each with the promise it answers; the request being
    /// run has given up its completion.
    queue: RefCell<VecDeque<(Option<Resume>, O)>>,
    /// What the stopped body's frames hold that no scope does (see [`Held`]).
    held: Frames,
    /// For an array's, a map's, a set's or a string's iterator, which it is and what it has left to give.
    listing: Option<ListKind>,
    list: RefCell<Option<Iter>>,
}

thread_local! {
    /// Stopped bodies of generators nothing reaches any more, each to be unwound at the next safe point: the start
    /// of a render or of a collection (see [`Interp::unwind_abandoned`]).
    static ABANDONED: RefCell<Vec<Abandoned>> = const { RefCell::new(Vec::new()) };
    /// Whether a body is being unwound now: any stop it reaches answers [`Resume::Abandon`].
    static UNWINDING: Cell<bool> = const { Cell::new(false) };
    /// The numbers of the interpreters alive on this thread, and the next to give: a world is known by its number,
    /// never by its address, which a later world may be given.
    static WORLDS: RefCell<(usize, Vec<usize>)> = const { RefCell::new((0, Vec::new())) };
}

/// A number for a new interpreter, alive until [`close_world`].
pub(crate) fn open_world() -> usize {
    WORLDS.with(|w| {
        let mut w = w.borrow_mut();
        w.0 += 1;
        let id = w.0;
        w.1.push(id);
        id
    })
}

fn world_alive(id: usize) -> bool {
    WORLDS.try_with(|w| w.borrow().1.contains(&id)).unwrap_or(false)
}

/// A stopped body whose generator is gone: what continuing it to its end needs.
struct Abandoned {
    world: usize,
    fiber: Fiber,
    depth: usize,
    held: Frames,
}

impl Gen {
    /// The stopped body, taken out to be unwound: `None` when it never started (its start is dropped as a value)
    /// or has ended.
    fn take_stopped(&self) -> Option<Abandoned> {
        let fiber = self.fiber.borrow_mut().take()?;
        if !fiber.started() {
            return None;
        }
        Some(Abandoned {
            world: self.world,
            fiber,
            depth: self.depth.get(),
            held: Frames {
                values: RefCell::new(self.held.values.take()),
                at: RefCell::new(self.held.at.take()),
                rel: Cell::new(self.held.rel.get()),
            },
        })
    }
}

impl Drop for Gen {
    fn drop(&mut self) {
        // Dropped anywhere: in the middle of a property write, during a collection. The body is unwound later.
        if let Some(a) = self.take_stopped() {
            // A body whose world has ended is not continued: its stack goes back, what it holds stays.
            if world_alive(a.world) {
                let _ = ABANDONED.try_with(|q| q.borrow_mut().push(a));
            }
        }
    }
}

/// The built-in lists with iterators of their own: each kind has its own prototype and `next`.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ListKind {
    Array,
    Map,
    Set,
    String,
}

impl ListKind {
    fn names(self) -> (&'static str, &'static str, &'static str) {
        match self {
            ListKind::Array => ("%ArrayIteratorPrototype%", "Array Iterator", "list.next.array"),
            ListKind::Map => ("%MapIteratorPrototype%", "Map Iterator", "list.next.map"),
            ListKind::Set => ("%SetIteratorPrototype%", "Set Iterator", "list.next.set"),
            ListKind::String => ("%StringIteratorPrototype%", "String Iterator", "list.next.string"),
        }
    }

    fn of_next(native: &str) -> Option<ListKind> {
        Some(match native {
            "list.next.array" => ListKind::Array,
            "list.next.map" => ListKind::Map,
            "list.next.set" => ListKind::Set,
            "list.next.string" => ListKind::String,
            _ => return None,
        })
    }
}

impl Gen {
    pub fn trace(&self, values: &mut Vec<V>, scopes: &mut Vec<Shared<Scope>>) {
        scopes.extend(self.scope.iter().cloned());
        scopes.extend(self.held.at.borrow().iter().cloned());
        values.extend(self.held.values.borrow().iter().cloned());
        match &*self.list.borrow() {
            Some(Iter::Array(o, _)) => values.push(V::Obj(o.clone())),
            Some(Iter::List(rest)) => values.extend(rest.as_slice().iter().cloned()),
            Some(Iter::Coll(c)) => values.push(V::Obj(c.of.clone())),
            Some(Iter::Obj { it, next, .. }) => values.extend([it.clone(), next.clone()]),
            None => {}
        }
        values.extend(self.roots.borrow().iter().cloned());
        values.extend(self.underlying.iter().cloned());
        for (r, p) in self.queue.borrow().iter() {
            values.push(V::Obj(p.clone()));
            if let Some(Resume::Next(v) | Resume::Throw(v) | Resume::Return(v)) = r {
                values.push(v.clone());
            }
        }
    }
}

/// What the frames of a generator's body hold that the collector could not otherwise reach.
///
/// A stopped body's frames are on its own stack, where marking does not look: the block scopes it is inside, the
/// iterator of a `for...of`, the operands an expression had worked out before a `yield` in it (`f(a(), yield)`),
/// the error a `finally` will throw again. They are kept here while the body runs, and in the generator while it
/// is stopped, so the collector marks them like any other value.
///
/// The scopes are reached through the innermost one the body stopped in: every block it is inside is an
/// ancestor of that. The values are pushed by the frames that make them and taken off as those frames end.
pub struct Frames {
    values: RefCell<Vec<V>>,
    /// The scope of the innermost expression that may stop the body, while one is being evaluated.
    at: RefCell<Option<Shared<Scope>>>,
    /// The call level, counted from the one the body runs at, of the expression that may stop the body; while
    /// one is being evaluated at that level, the interpreter keeps every operand it works out.
    rel: Cell<usize>,
}

/// [`Frames`] of the body running now, kept by the interpreter.
pub struct Held {
    /// Whether a generator's body is running (and not an `async` function it called, whose frames never stop).
    on: Cell<bool>,
    /// The call level the running body was continued at.
    base: Cell<usize>,
    frames: Frames,
}

impl Default for Frames {
    fn default() -> Self {
        Frames {
            values: RefCell::new(Vec::new()),
            at: RefCell::new(None),
            rel: Cell::new(NONE),
        }
    }
}

impl Default for Held {
    fn default() -> Self {
        Held {
            on: Cell::new(false),
            base: Cell::new(0),
            frames: Frames::default(),
        }
    }
}

const NONE: usize = usize::MAX;

/// Keeps what [`Held::hold`] pushed until it is dropped.
pub struct Hold<'a>(Option<(&'a Held, usize)>);

impl Drop for Hold<'_> {
    fn drop(&mut self) {
        if let Some((h, mark)) = self.0 {
            h.frames.values.borrow_mut().truncate(mark);
        }
    }
}

/// Puts back the scope [`Held::at`] replaced.
pub struct At<'a>(&'a Held, Option<Shared<Scope>>);

impl Drop for At<'_> {
    fn drop(&mut self) {
        *self.0.frames.at.borrow_mut() = self.1.take();
    }
}

/// What [`Held::begin`] replaced, given back to [`Held::end`].
pub struct Region {
    rel: usize,
    at: Option<Shared<Scope>>,
    values: usize,
}

/// What a generator's start or an `async` call replaced, given back when it ends.
pub struct Saved {
    on: bool,
    base: usize,
    rel: usize,
    frames: Option<Frames>,
}

impl Held {
    /// Whether an expression evaluated at call level `depth` is one whose operands are kept.
    #[inline(always)]
    pub fn here(&self, depth: usize) -> bool {
        let rel = self.frames.rel.get();
        rel != NONE && depth.wrapping_sub(self.base.get()) == rel
    }

    /// Keeps `v` while the guard lives, when a generator's body is running and `v` is an object.
    #[inline]
    pub fn hold(&self, v: &V) -> Hold<'_> {
        if !self.on.get() || !matches!(v, V::Obj(_)) {
            return Hold(None);
        }
        self.hold_all(std::iter::once(v.clone()))
    }

    /// Keeps every value of `values` while the guard lives.
    #[cold]
    pub fn hold_all(&self, values: impl Iterator<Item = V>) -> Hold<'_> {
        if !self.on.get() {
            return Hold(None);
        }
        let mut list = self.frames.values.borrow_mut();
        let mark = list.len();
        list.extend(values.filter(|v| matches!(v, V::Obj(_))));
        Hold(Some((self, mark)))
    }

    /// Keeps the iterator `i` reads from.
    #[inline]
    pub fn hold_iter(&self, i: &Iter) -> Hold<'_> {
        if !self.on.get() {
            return Hold(None);
        }
        match i {
            Iter::Array(o, _) => self.hold_all(std::iter::once(V::Obj(o.clone()))),
            Iter::List(rest) => self.hold_all(rest.as_slice().iter().cloned()),
            Iter::Coll(c) => self.hold_all(std::iter::once(V::Obj(c.of.clone()))),
            Iter::Obj { it, next, .. } => self.hold_all([it.clone(), next.clone()].into_iter()),
        }
    }

    /// Starts evaluating an expression that may stop the body, in `scope` at call level `depth`.
    pub fn begin(&self, depth: usize, scope: &Shared<Scope>) -> Region {
        Region {
            rel: self.frames.rel.replace(depth.wrapping_sub(self.base.get())),
            at: self.frames.at.replace(Some(scope.clone())),
            values: self.frames.values.borrow().len(),
        }
    }

    /// The body may stop while the guard lives, in `scope`.
    pub fn at(&self, scope: &Shared<Scope>) -> At<'_> {
        At(self, self.frames.at.replace(Some(scope.clone())))
    }

    pub fn end(&self, r: Region) {
        self.frames.values.borrow_mut().truncate(r.values);
        self.frames.rel.set(r.rel);
        *self.frames.at.borrow_mut() = r.at;
    }

    /// The number of values kept, to [`Held::truncate`] back to.
    #[inline]
    pub fn mark(&self) -> usize {
        self.frames.values.borrow().len()
    }

    #[inline]
    pub fn truncate(&self, mark: usize) {
        self.frames.values.borrow_mut().truncate(mark);
    }

    #[inline]
    pub fn push(&self, v: V) {
        self.frames.values.borrow_mut().push(v);
    }

    /// An `async` function called from the body: its frames never stop, so nothing of them is kept.
    pub fn pause(&self) -> Saved {
        Saved {
            on: self.on.replace(false),
            base: self.base.get(),
            rel: self.frames.rel.replace(NONE),
            frames: None,
        }
    }

    pub fn unpause(&self, s: Saved) {
        self.on.set(s.on);
        self.base.set(s.base);
        self.frames.rel.set(s.rel);
    }

    /// `g`'s body continues at call level `depth`: its frames become the ones kept.
    fn enter(&self, held: &Frames, depth: usize) -> Saved {
        let mine = self.swap_frames(held);
        Saved {
            on: self.on.replace(true),
            base: self.base.replace(depth),
            rel: NONE,
            frames: Some(mine),
        }
    }

    /// `g`'s body stopped or ended: what its frames hold goes back into it.
    fn leave(&self, held: &Frames, s: Saved) {
        let theirs = self.swap_frames(&Frames::default());
        held.values.replace(theirs.values.take());
        held.at.replace(theirs.at.take());
        held.rel.set(theirs.rel.get());
        if let Some(f) = s.frames {
            self.swap_frames(&f);
        }
        self.on.set(s.on);
        self.base.set(s.base);
    }

    /// Puts `with`'s contents in place of the running frames' and answers what was there.
    fn swap_frames(&self, with: &Frames) -> Frames {
        Frames {
            values: RefCell::new(self.frames.values.replace(with.values.take())),
            at: RefCell::new(self.frames.at.replace(with.at.take())),
            rel: Cell::new(self.frames.rel.replace(with.rel.get())),
        }
    }
}

/// An iterator as `for...of`, a spread or a destructuring reads it, one value at a time.
pub enum Iter {
    /// An array, read by index as the loop goes, so an item added during it is reached as JavaScript reaches it.
    Array(O, usize),
    /// Values known up front: a string's characters, a map's or a set's entries.
    List(std::vec::IntoIter<V>),
    /// Any other iterator, through its `next`; `sync` marks one read by `for await` through its synchronous protocol.
    Obj { it: V, next: V, sync: bool },
    /// A map's or a set's entries, read at a cursor as the loop goes (see `collection`).
    Coll(super::collection::Cursor),
}

impl<'p> Interp<'p> {
    // ---- intrinsics ------------------------------------------------------------------------------------------

    /// A built-in prototype made once per world: `init` fills it in.
    pub(crate) fn gen_intrinsic(&self, name: &'static str, parent: Option<O>, init: impl FnOnce(&O)) -> O {
        if let Some(V::Obj(o)) = self.natives.borrow().get(name) {
            return o.clone();
        }
        let o = O::new(Kind::Plain, parent);
        self.natives.borrow_mut().insert(name, V::Obj(o.clone()));
        init(&o);
        o
    }

    /// A built-in method as a writable, configurable, non-enumerable property, with its `name` and `length`.
    pub(crate) fn builtin_method(&self, o: &O, key: &str, native: &'static str, len: u32) {
        let f = self.native(native);
        if let V::Obj(f) = &f {
            let name = match key.strip_prefix("@@") {
                Some(symbol) => format!("[{symbol}]"),
                None => key.to_string(),
            };
            put(f, "name", V::Str(Str::from(name)), META);
            put(f, "length", V::Num(len as f64), META);
        }
        put(o, key, f, METHOD);
    }

    /// `%IteratorPrototype%`: `[Symbol.iterator]() { return this }` and the helpers.
    pub fn iterator_prototype(&self) -> O {
        self.gen_intrinsic("%IteratorPrototype%", None, |p| {
            self.builtin_method(p, "@@Symbol.iterator", "iter.self", 0);
            for (k, n, len) in super::iter::HELPERS {
                self.builtin_method(p, k, n, len);
            }
            let tag = Slot::Accessor(Some(self.native("iter.tag-get")), Some(self.native("iter.tag-set")));
            let ctor = Slot::Accessor(Some(self.native("iter.ctor-get")), Some(self.native("iter.ctor-set")));
            p.0.borrow_mut()
                .props
                .insert(super::props::intern("@@Symbol.toStringTag"), tag);
            p.0.borrow_mut().props.insert(super::props::intern("constructor"), ctor);
            p.0.borrow_mut().set_attr("@@Symbol.toStringTag", METHOD);
            p.0.borrow_mut().set_attr("constructor", METHOD);
        })
    }

    pub fn async_iterator_prototype(&self) -> O {
        self.gen_intrinsic("%AsyncIteratorPrototype%", None, |p| {
            self.builtin_method(p, "@@Symbol.asyncIterator", "iter.self", 0);
        })
    }

    fn function_prototype(&self) -> Option<O> {
        self.native("Function.prototype").obj().cloned()
    }

    /// `%GeneratorFunction.prototype%` or `%AsyncGeneratorFunction.prototype%`: what a generator function inherits.
    pub fn generator_function_prototype(&self, is_async: bool) -> O {
        let (name, ctor, tag) = if is_async {
            (
                "%AsyncGeneratorFunction.prototype%",
                "AsyncGeneratorFunction",
                "AsyncGeneratorFunction",
            )
        } else {
            (
                "%GeneratorFunction.prototype%",
                "GeneratorFunction",
                "GeneratorFunction",
            )
        };
        self.gen_intrinsic(name, self.function_prototype(), |p| {
            let objects = self.generator_prototype(is_async);
            put(p, "prototype", V::Obj(objects.clone()), TAG);
            put(&objects, "constructor", V::Obj(p.clone()), TAG);
            put(p, "@@Symbol.toStringTag", V::str(tag), TAG);
            let c = self.native(ctor);
            if let V::Obj(c) = &c {
                put(c, "prototype", V::Obj(p.clone()), FIXED);
                c.0.borrow_mut().proto = self.native("Function").obj().cloned();
            }
            put(p, "constructor", c, TAG);
        })
    }

    /// `%GeneratorPrototype%` or `%AsyncGeneratorPrototype%`: `next`, `return` and `throw`.
    pub fn generator_prototype(&self, is_async: bool) -> O {
        if is_async {
            self.gen_intrinsic(
                "%AsyncGeneratorPrototype%",
                Some(self.async_iterator_prototype()),
                |p| {
                    self.builtin_method(p, "next", "agen.next", 1);
                    self.builtin_method(p, "return", "agen.return", 1);
                    self.builtin_method(p, "throw", "agen.throw", 1);
                    put(p, "@@Symbol.toStringTag", V::str("AsyncGenerator"), TAG);
                },
            )
        } else {
            self.gen_intrinsic("%GeneratorPrototype%", Some(self.iterator_prototype()), |p| {
                self.builtin_method(p, "next", "gen.next", 1);
                self.builtin_method(p, "return", "gen.return", 1);
                self.builtin_method(p, "throw", "gen.throw", 1);
                put(p, "@@Symbol.toStringTag", V::str("Generator"), TAG);
            })
        }
    }

    pub fn helper_prototype(&self) -> O {
        self.gen_intrinsic("%IteratorHelperPrototype%", Some(self.iterator_prototype()), |p| {
            self.builtin_method(p, "next", "helper.next", 0);
            self.builtin_method(p, "return", "helper.return", 0);
            put(p, "@@Symbol.toStringTag", V::str("Iterator Helper"), TAG);
        })
    }

    /// The object a function value is: a generator function's inherits from `%GeneratorFunction.prototype%` and
    /// has its own `prototype`, the one its generators inherit from.
    #[inline]
    pub(crate) fn func_object(&self, clo: Closure) -> V {
        if !clo.func.gen {
            return V::Obj(O::new(Kind::Func(Shared::new(clo)), None));
        }
        self.generator_function(clo)
    }

    #[inline(never)]
    fn generator_function(&self, clo: Closure) -> V {
        let is_async = clo.func.is_async;
        let f = O::new(
            Kind::Func(Shared::new(clo)),
            Some(self.generator_function_prototype(is_async)),
        );
        let objects = O::new(Kind::Plain, Some(self.generator_prototype(is_async)));
        // Writable, not enumerable, not configurable, as a generator function's `prototype` is.
        put(&f, "prototype", V::Obj(objects), NO_ENUM | NO_CONFIG);
        V::Obj(f)
    }

    // ---- running a generator ---------------------------------------------------------------------------------

    /// Unwinds the stopped bodies of this world's generators that nothing reaches any more: each is continued
    /// once with [`Ctl::Abandon`], which every frame passes on, giving up what it holds, until the body ends and
    /// its stack goes back to be used again. Runs where nothing is borrowed: before a render and a collection.
    pub fn unwind_abandoned(&self) {
        let me = self.world;
        loop {
            let next = ABANDONED.with(|q| {
                let mut q = q.borrow_mut();
                let at = q.iter().position(|a| a.world == me)?;
                Some(q.swap_remove(at))
            });
            match next {
                Some(a) => self.unwind(a),
                None => return,
            }
        }
    }

    /// Unwinds `g`'s stopped body now: the collector found nothing reaches it.
    pub(crate) fn unwind_unreachable(&self, g: &Gen) {
        if let Some(a) = g.take_stopped() {
            self.unwind(a);
        }
    }

    /// Lets go of what this world keeps between renders, unwinding each generator body that lets go of, until
    /// nothing more is let go. What is left is held only in cycles, for a collection to free.
    pub(crate) fn release_world(&self) {
        loop {
            self.unwind_abandoned();
            let globals = std::mem::take(&mut *self.globals.borrow_mut());
            let natives = std::mem::take(&mut *self.natives.borrow_mut());
            self.natives_at.borrow_mut().clear();
            let kept = std::mem::take(&mut *self.kept.borrow_mut());
            let lits = std::mem::take(&mut *self.lits.borrow_mut());
            let namespaces = std::mem::take(&mut *self.namespaces.borrow_mut());
            let any = globals.iter().any(Option::is_some)
                || !natives.is_empty()
                || !kept.is_empty()
                || !lits.is_empty()
                || !namespaces.is_empty();
            drop((globals, natives, kept, lits, namespaces));
            let queued = ABANDONED.with(|q| q.borrow().iter().any(|a| a.world == self.world));
            if !any && !queued {
                break;
            }
        }
    }

    /// Ends this world: what it keeps is let go (see [`Interp::release_world`]), and a body still stopped after
    /// that, held in a cycle, has its stack given back without being continued.
    pub(crate) fn close_world(&self) {
        self.release_world();
        let me = self.world;
        WORLDS.with(|w| w.borrow_mut().1.retain(|&id| id != me));
        let rest: Vec<Abandoned> = ABANDONED.with(|q| {
            let mut q = q.borrow_mut();
            let (mine, others) = std::mem::take(&mut *q).into_iter().partition(|a| a.world == me);
            *q = others;
            mine
        });
        drop(rest);
    }

    fn unwind(&self, mut a: Abandoned) {
        // No generator is the running one: whatever the body stops at answers `Abandon`, and nothing it ends with
        // is written anywhere.
        self.running.borrow_mut().push(None);
        let depth = self.depth.get();
        let base = self.stack_base.get();
        self.depth.set(depth + a.depth);
        self.stack_base.set(a.fiber.top());
        let held = self.held.enter(&a.held, depth);
        let was = UNWINDING.with(|u| u.replace(true));
        a.fiber.resume();
        UNWINDING.with(|u| u.set(was));
        self.held.leave(&a.held, held);
        self.depth.set(depth);
        self.stack_base.set(base);
        self.running.borrow_mut().pop();
    }

    fn generator_object(&self, brand: Brand, proto: O, scope: Option<Shared<Scope>>, roots: Vec<V>) -> (O, Rc<Gen>) {
        let g = Rc::new(Gen {
            state: Cell::new(State::Start),
            brand,
            fiber: RefCell::new(None),
            suspender: Cell::new(None),
            input: RefCell::new(None),
            output: RefCell::new(None),
            depth: Cell::new(0),
            world: self.world,
            scope,
            roots: RefCell::new(roots),
            underlying: None,
            queue: RefCell::new(VecDeque::new()),
            held: Frames::default(),
            listing: None,
            list: RefCell::new(None),
        });
        (O::new(Kind::Generator(g.clone()), Some(proto)), g)
    }

    /// Gives `g` a fiber that runs `body` with this interpreter; `false` where fibers are not available.
    fn give_fiber(&self, g: &Gen, body: impl FnOnce(&Interp<'_>) -> R<V> + 'static) -> bool {
        let it = self as *const Interp<'p> as usize;
        let fiber = Fiber::new(Box::new(move |_| {
            // SAFETY: a generator is only resumed by the interpreter that made it (see `resume`), which is alive
            // while it runs the fiber; the fiber is never resumed once that interpreter is gone.
            let it = unsafe { &*(it as *const Interp<'static>) };
            let r = body(it);
            if let Some(Some(g)) = it.running.borrow().last() {
                g.output.replace(Some(Out::Done(r)));
            }
        }));
        match fiber {
            Some(f) => {
                g.suspender.set(Some(f.suspender()));
                *g.fiber.borrow_mut() = Some(f);
                true
            }
            None => false,
        }
    }

    /// A call of a generator function `f`: the parameters are bound now, the body waits for the first `next()`.
    pub(crate) fn call_generator(&self, f: &V, clo: &Closure, this: V, args: Vec<V>) -> R<V> {
        let _depth = self.enter()?;
        let scope = self.fn_scope(&clo.func, &clo.env);
        let cx = Cx {
            scope,
            this: clo.this.clone().unwrap_or(this),
            home: clo.home.clone(),
            class: None,
        };
        if clo.func.args {
            let list = V::Obj(O::new(Kind::Array(args.clone()), None));
            cx.scope.declare(&Str::from("arguments"), list);
        }
        self.bind_params(clo.func.params(), args, &cx)?;
        let is_async = clo.func.is_async;
        let proto = match self.get_str(f, "prototype")? {
            V::Obj(o) => o,
            _ => self.generator_prototype(is_async),
        };
        let brand = if is_async { Brand::Async } else { Brand::Sync };
        let mut roots = vec![cx.this.clone(), f.clone()];
        roots.extend(cx.home.iter().map(|h| V::Obj(h.clone())));
        let (o, g) = self.generator_object(brand, proto, Some(cx.scope.clone()), roots);
        let func = clo.func.clone();
        let made = self.give_fiber(&g, move |it| {
            let body = super::compile::Body::of_func(&func);
            match body.call(it, &cx) {
                // An `async` generator's `return` awaits what it returns.
                Ok(v @ V::Obj(_)) if is_async => it.gen_await(v),
                r => r,
            }
        });
        if !made {
            return self.unsupported("a generator on a platform without fibers");
        }
        Ok(V::Obj(o))
    }

    /// An iterator helper: `body` runs on a fiber and yields through [`Interp::gen_yield`]. `roots` are the
    /// values `body` keeps (the function a `map` calls), which the collector reaches through the helper.
    pub(crate) fn helper_object(
        &self,
        underlying: V,
        roots: Vec<V>,
        body: impl FnOnce(&Interp<'_>) -> R<V> + 'static,
    ) -> R<V> {
        let proto = self.helper_prototype();
        let g = Rc::new(Gen {
            state: Cell::new(State::Start),
            brand: Brand::Helper,
            fiber: RefCell::new(None),
            suspender: Cell::new(None),
            input: RefCell::new(None),
            output: RefCell::new(None),
            depth: Cell::new(0),
            world: self.world,
            scope: None,
            roots: RefCell::new(roots),
            underlying: Some(underlying),
            queue: RefCell::new(VecDeque::new()),
            held: Frames::default(),
            listing: None,
            list: RefCell::new(None),
        });
        if !self.give_fiber(&g, body) {
            return self.unsupported("an iterator helper on a platform without fibers");
        }
        Ok(V::Obj(O::new(Kind::Generator(g), Some(proto))))
    }

    /// A generator that yields nothing, as an example of an iterator (what `Iterator.prototype`'s members are
    /// asked about).
    pub(crate) fn sample_iterator(&self) -> R<V> {
        let (o, g) = self.generator_object(Brand::Sync, self.generator_prototype(false), None, Vec::new());
        if !self.give_fiber(&g, |_| Ok(V::Undef)) {
            return self.unsupported("a generator on a platform without fibers");
        }
        Ok(V::Obj(o))
    }

    /// The wrapper `Iterator.from` makes: `next` and `return` go to `it`.
    pub(crate) fn wrap_object(&self, it: V, next: V, proto: O) -> V {
        let (o, _) = self.generator_object(Brand::Wrap, proto, None, vec![it, next]);
        V::Obj(o)
    }

    /// The iterator and `next` a wrapper made by `Iterator.from` forwards to.
    pub(crate) fn wrapped(&self, this: &V) -> Option<(V, V)> {
        let o = this.obj()?;
        let d = o.0.borrow();
        match &d.kind {
            Kind::Generator(g) if g.brand == Brand::Wrap => {
                let roots = g.roots.borrow();
                Some((roots.first()?.clone(), roots.get(1)?.clone()))
            }
            _ => None,
        }
    }

    /// Continues `g`'s body with `msg` until it stops again.
    fn resume(&self, g: &Rc<Gen>, msg: Resume) -> R<Out> {
        if g.world != self.world {
            return self.type_error("a generator made by another render");
        }
        let Some(mut fiber) = g.fiber.borrow_mut().take() else {
            g.state.set(State::Done);
            return Ok(Out::Done(Ok(V::Undef)));
        };
        g.state.set(State::Running);
        g.input.replace(Some(msg));
        self.running.borrow_mut().push(Some(g.clone()));
        // The body counts its call levels from the caller's and measures its stack from its own.
        let depth = self.depth.get();
        let base = self.stack_base.get();
        self.depth.set(depth + g.depth.get());
        self.stack_base.set(fiber.top());
        let held = self.held.enter(&g.held, depth);
        let finished = fiber.resume();
        self.held.leave(&g.held, held);
        g.depth.set(self.depth.get().saturating_sub(depth));
        self.depth.set(depth);
        self.stack_base.set(base);
        self.running.borrow_mut().pop();
        if !finished {
            *g.fiber.borrow_mut() = Some(fiber);
        }
        let out = g.output.take().unwrap_or(Out::Done(Ok(V::Undef)));
        g.state.set(match out {
            Out::Done(_) => State::Done,
            // Still running, as far as a new request can tell: it waits its turn.
            Out::Await => State::Running,
            _ => State::Suspended,
        });
        Ok(out)
    }

    /// Stops the running body with `out`; answers how it is continued.
    fn gen_suspend(&self, out: Out) -> Resume {
        // Nothing of the generator is held across the switch: a body never continued holds no reference to it.
        let s = {
            let running = self.running.borrow();
            let Some(Some(g)) = running.last() else {
                // A body being unwound that tries to stop again is not continued: it goes on unwinding.
                if UNWINDING.with(Cell::get) {
                    return Resume::Abandon;
                }
                return Resume::Throw(self.error("SyntaxError", "yield outside a generator"));
            };
            g.output.replace(Some(out));
            g.suspender.get()
        };
        if let Some(s) = s {
            s.suspend();
        }
        let running = self.running.borrow();
        match running.last() {
            Some(Some(g)) => g.input.take().unwrap_or(Resume::Next(V::Undef)),
            // Continued by `unwind`: nothing will ever ask this body for a value again.
            _ if UNWINDING.with(Cell::get) => Resume::Abandon,
            _ => Resume::Next(V::Undef),
        }
    }

    /// `await v`: in the body of an `async` generator the body stops until `v` settles, and what called it
    /// carries on, as JavaScript does; anywhere else, the value once it has settled (see `await_value`).
    pub(crate) fn await_any(&self, v: V) -> R<V> {
        if self.running_brand() == Brand::Async {
            return self.gen_await(v);
        }
        self.await_value(v)
    }

    /// Stops the running `async` generator until `v` settles.
    fn gen_await(&self, v: V) -> R<V> {
        let Some(Some(g)) = self.running.borrow().last().cloned() else {
            return self.await_value(v);
        };
        let p = match &v {
            V::Obj(o) if Self::is_promise(&v) => o.clone(),
            _ => {
                let p = self.new_promise();
                self.resolve_promise(&p, v)?;
                p
            }
        };
        self.on_settled(&g, &p, "agen.await-ok", "agen.await-err")?;
        drop(g);
        match self.gen_suspend(Out::Await) {
            Resume::Next(x) => Ok(x),
            Resume::Throw(e) => Err(Ctl::Throw(e)),
            Resume::Return(x) => Err(Ctl::Ret(x)),
            Resume::Abandon => Err(Ctl::Abandon),
        }
    }

    /// Runs `ok` or `err`, built-in methods of `g`, as a job once `p` settles.
    fn on_settled(&self, g: &Rc<Gen>, p: &O, ok: &'static str, err: &'static str) -> R<()> {
        let holder = V::Obj(O::new(Kind::Generator(g.clone()), None));
        let ok = V::Obj(O::new(Kind::Native(ok, Some(holder.clone())), None));
        let err = V::Obj(O::new(Kind::Native(err, Some(holder)), None));
        self.promise_native("promise.then", &V::Obj(p.clone()), &[ok, err])?;
        Ok(())
    }

    /// `yield v` from Rust code running as a generator's body: what `next(x)` gave, or the throw or return.
    pub(crate) fn gen_yield(&self, v: V) -> R<V> {
        match self.gen_suspend(Out::Yield(v)) {
            Resume::Next(x) => Ok(x),
            Resume::Throw(e) => Err(Ctl::Throw(e)),
            Resume::Return(x) => Err(Ctl::Ret(x)),
            Resume::Abandon => Err(Ctl::Abandon),
        }
    }

    /// The kind of generator whose body is running innermost; `Sync` outside any, or inside an `async` function
    /// called from one.
    fn running_brand(&self) -> Brand {
        match self.running.borrow().last() {
            Some(Some(g)) => g.brand,
            _ => Brand::Sync,
        }
    }

    /// `yield v` and `yield* v` in a generator's body.
    pub(crate) fn eval_yield(&self, v: Option<&E>, delegate: bool, cx: &Cx) -> R<V> {
        let value = match v {
            Some(e) => self.eval(e, cx)?,
            None => V::Undef,
        };
        let is_async = self.running_brand() == Brand::Async;
        if delegate {
            return self.yield_star(value, is_async);
        }
        if !is_async {
            return self.gen_yield(value);
        }
        let value = self.gen_await(value)?;
        match self.gen_suspend(Out::Yield(value)) {
            Resume::Next(x) => Ok(x),
            Resume::Throw(e) => Err(Ctl::Throw(e)),
            // An `async` generator awaits the value it is asked to return with.
            Resume::Return(x) => Err(Ctl::Ret(self.gen_await(x)?)),
            Resume::Abandon => Err(Ctl::Abandon),
        }
    }

    /// `yield*`: every step of the inner iterator is a step of this generator, and `throw`/`return` go to it.
    fn yield_star(&self, v: V, is_async: bool) -> R<V> {
        let (iterator, next) = if is_async {
            match self.get_async_iter(&v)? {
                Iter::Obj { it, next, sync: false } => (it, next),
                // A synchronous iterator: its results are awaited as an `async` iterator's would be.
                Iter::Obj { it, next, sync: true } => return self.yield_star_from_sync(it, next),
                list => {
                    let it = self.list_iterator(list)?;
                    let next = self.get_str(&it, "next")?;
                    return self.yield_star_from_sync(it, next);
                }
            }
        } else {
            let it = self.get_iterator_object(&v)?;
            let next = self.get_str(&it, "next")?;
            (it, next)
        };
        let _held = self.held.hold_all([iterator.clone(), next.clone()].into_iter());
        let settle = |r: V| -> R<V> {
            let r = if is_async { self.gen_await(r)? } else { r };
            if !matches!(r, V::Obj(_)) {
                return self.type_error(format!("Iterator result {} is not an object", self.describe(&r)));
            }
            Ok(r)
        };
        let mut received = Resume::Next(V::Undef);
        loop {
            let r = match received {
                Resume::Abandon => return Err(Ctl::Abandon),
                Resume::Next(x) => settle(self.call(&next, iterator.clone(), vec![x])?)?,
                Resume::Throw(x) => {
                    let m = self.get_str(&iterator, "throw")?;
                    if m.is_nullish() {
                        // The protocol is broken: the inner iterator is closed, and the delegation fails.
                        let close = self.get_str(&iterator, "return")?;
                        if !close.is_nullish() {
                            let r = self.call(&close, iterator.clone(), vec![])?;
                            settle(r)?;
                        }
                        return self.type_error("The iterator does not provide a 'throw' method");
                    }
                    settle(self.call(&m, iterator.clone(), vec![x])?)?
                }
                Resume::Return(x) => {
                    let m = self.get_str(&iterator, "return")?;
                    if m.is_nullish() {
                        let x = if is_async { self.gen_await(x)? } else { x };
                        return Err(Ctl::Ret(x));
                    }
                    let r = settle(self.call(&m, iterator.clone(), vec![x])?)?;
                    if self.get_str(&r, "done")?.truthy() {
                        return Err(Ctl::Ret(self.get_str(&r, "value")?));
                    }
                    r
                }
            };
            if self.get_str(&r, "done")?.truthy() {
                return self.get_str(&r, "value");
            }
            received = if is_async {
                let value = self.get_str(&r, "value")?;
                self.gen_suspend(Out::Yield(value))
            } else {
                self.gen_suspend(Out::Raw(r))
            };
        }
    }

    /// `yield*` in an `async` generator over a synchronous iterable, as `CreateAsyncFromSyncIterator` reads it.
    fn yield_star_from_sync(&self, iterator: V, next: V) -> R<V> {
        let _held = self.held.hold_all([iterator.clone(), next.clone()].into_iter());
        let mut received = Resume::Next(V::Undef);
        loop {
            let r = match received {
                Resume::Abandon => return Err(Ctl::Abandon),
                Resume::Next(x) => self.call(&next, iterator.clone(), vec![x])?,
                Resume::Throw(x) => {
                    let m = self.get_str(&iterator, "throw")?;
                    if m.is_nullish() {
                        let close = self.get_str(&iterator, "return")?;
                        if !close.is_nullish() {
                            self.call(&close, iterator.clone(), vec![])?;
                        }
                        return self.type_error("The iterator does not provide a 'throw' method");
                    }
                    self.call(&m, iterator.clone(), vec![x])?
                }
                Resume::Return(x) => {
                    let m = self.get_str(&iterator, "return")?;
                    if m.is_nullish() {
                        return Err(Ctl::Ret(self.gen_await(x)?));
                    }
                    let r = self.call(&m, iterator.clone(), vec![x])?;
                    self.result_object(&r)?;
                    let done = self.get_str(&r, "done")?.truthy();
                    let value = self.gen_await(self.get_str(&r, "value")?)?;
                    if done {
                        return Err(Ctl::Ret(value));
                    }
                    received = self.gen_suspend(Out::Yield(value));
                    continue;
                }
            };
            self.result_object(&r)?;
            let done = self.get_str(&r, "done")?.truthy();
            let value = self.gen_await(self.get_str(&r, "value")?)?;
            if done {
                return Ok(value);
            }
            received = self.gen_suspend(Out::Yield(value));
        }
    }

    fn result_object(&self, r: &V) -> R<()> {
        if !matches!(r, V::Obj(_)) {
            return self.type_error(format!("Iterator result {} is not an object", self.describe(r)));
        }
        Ok(())
    }

    /// `{ value, done }`.
    pub fn iter_result(&self, value: V, done: bool) -> V {
        let o = O::new(Kind::Plain, None);
        o.set_own("value", value);
        o.set_own("done", V::Bool(done));
        V::Obj(o)
    }

    fn gen_of(&self, this: &V, brand: Brand, method: &str) -> R<Rc<Gen>> {
        if let V::Obj(o) = this {
            if let Kind::Generator(g) = &o.0.borrow().kind {
                if g.brand == brand {
                    return Ok(g.clone());
                }
            }
        }
        self.type_error(format!(
            "{method} method called on incompatible receiver {}",
            self.describe(this)
        ))
    }

    /// `next`, `return` or `throw` of a generator or an iterator helper.
    fn step_sync(&self, g: &Rc<Gen>, msg: Resume) -> R<V> {
        match g.state.get() {
            State::Running => return self.type_error("Generator is already running"),
            State::Start | State::Done if !matches!(msg, Resume::Next(_)) => {
                let first = g.state.get() == State::Start;
                g.state.set(State::Done);
                *g.fiber.borrow_mut() = None;
                if first && g.brand == Brand::Helper {
                    if let Some(u) = g.underlying.as_ref().filter(|u| matches!(u, V::Obj(_))) {
                        let close = self.get_str(u, "return")?;
                        if !close.is_nullish() {
                            let r = self.call(&close, u.clone(), vec![])?;
                            self.result_object(&r)?;
                        }
                    }
                }
                return match msg {
                    Resume::Return(v) => Ok(self.iter_result(v, true)),
                    Resume::Throw(e) => Err(Ctl::Throw(e)),
                    Resume::Abandon => Err(Ctl::Abandon),
                    Resume::Next(_) => unreachable!(),
                };
            }
            State::Done => return Ok(self.iter_result(V::Undef, true)),
            _ => {}
        }
        match self.resume(g, msg)? {
            Out::Yield(v) => Ok(self.iter_result(v, false)),
            Out::Raw(r) => Ok(r),
            Out::Done(Ok(v)) => Ok(self.iter_result(v, true)),
            Out::Done(Err(Ctl::Ret(v))) => Ok(self.iter_result(v, true)),
            Out::Done(Err(e)) => Err(e),
            // Only an `async` generator's body awaits.
            Out::Await => self.unsupported("await in a generator that is not async"),
        }
    }

    /// A request to an `async` generator: queued, answered by the promise returned.
    fn request_async(&self, this: &V, msg: Resume, method: &str) -> R<V> {
        let p = self.new_promise();
        let g = match self.gen_of(this, Brand::Async, method) {
            Ok(g) => g,
            Err(Ctl::Throw(e)) if !self.is_unsupported(&e) => {
                self.reject_promise(&p, e);
                return Ok(V::Obj(p));
            }
            Err(e) => return Err(e),
        };
        g.queue.borrow_mut().push_back((Some(msg), p.clone()));
        if g.state.get() != State::Running {
            self.drain_async(&g)?;
        }
        Ok(V::Obj(p))
    }

    /// Answers an `async` generator's queued requests in order, running its body for each, until the queue is
    /// empty or the body awaits.
    fn drain_async(&self, g: &Rc<Gen>) -> R<()> {
        loop {
            let state = g.state.get();
            if state == State::Running {
                return Ok(());
            }
            let msg = match g.queue.borrow_mut().front_mut() {
                Some((msg, _)) => msg.take(),
                None => return Ok(()),
            };
            let Some(msg) = msg else {
                return Ok(());
            };
            match (state, msg) {
                (State::Done, Resume::Next(_)) => self.answer(g, Ok(self.iter_result(V::Undef, true)))?,
                (State::Start | State::Done, Resume::Throw(e)) => {
                    g.state.set(State::Done);
                    *g.fiber.borrow_mut() = None;
                    self.answer(g, Err(Ctl::Throw(e)))?;
                }
                (State::Start | State::Done, Resume::Return(v)) => {
                    // The value is awaited before the request is answered, while the generator waits.
                    g.state.set(State::Running);
                    *g.fiber.borrow_mut() = None;
                    let p = match &v {
                        V::Obj(o) if Self::is_promise(&v) => o.clone(),
                        _ => {
                            let p = self.new_promise();
                            if let Err(e) = self.resolve_promise(&p, v) {
                                g.state.set(State::Done);
                                return Err(e);
                            }
                            p
                        }
                    };
                    self.on_settled(g, &p, "agen.return-ok", "agen.return-err")?;
                    return Ok(());
                }
                (_, msg) => {
                    let out = self.resume(g, msg)?;
                    self.answer_out(g, out)?;
                }
            }
        }
    }

    /// Answers the request being run with what the body stopped with; an `await` leaves it waiting.
    fn answer_out(&self, g: &Rc<Gen>, out: Out) -> R<()> {
        match out {
            Out::Await => Ok(()),
            Out::Yield(v) | Out::Raw(v) => self.answer(g, Ok(self.iter_result(v, false))),
            Out::Done(Ok(v)) | Out::Done(Err(Ctl::Ret(v))) => self.answer(g, Ok(self.iter_result(v, true))),
            Out::Done(Err(e)) => self.answer(g, Err(e)),
        }
    }

    /// Settles the promise of the request at the head of `g`'s queue.
    fn answer(&self, g: &Rc<Gen>, answer: R<V>) -> R<()> {
        let Some((_, p)) = g.queue.borrow_mut().pop_front() else {
            return Ok(());
        };
        match answer {
            Ok(r) => self.resolve_promise(&p, r),
            Err(Ctl::Throw(e)) if !self.is_unsupported(&e) => {
                self.reject_promise(&p, e);
                Ok(())
            }
            Err(e) => Err(e),
        }
    }

    /// What `on_settled` runs: the generator continues, or answers the `return` it was awaiting for.
    fn async_settled(&self, name: &str, this: &V, value: V) -> R<V> {
        let g = match this {
            V::Obj(o) => match &o.0.borrow().kind {
                Kind::Generator(g) => g.clone(),
                _ => return Ok(V::Undef),
            },
            _ => return Ok(V::Undef),
        };
        match name {
            "agen.await-ok" | "agen.await-err" => {
                let msg = if name == "agen.await-ok" {
                    Resume::Next(value)
                } else {
                    Resume::Throw(value)
                };
                let out = self.resume(&g, msg)?;
                self.answer_out(&g, out)?;
            }
            _ => {
                g.state.set(State::Done);
                let answer = if name == "agen.return-ok" {
                    Ok(self.iter_result(value, true))
                } else {
                    Err(Ctl::Throw(value))
                };
                self.answer(&g, answer)?;
            }
        }
        self.drain_async(&g)?;
        Ok(V::Undef)
    }

    /// The built-in methods of generators and iterators.
    pub(crate) fn generator_native(&self, name: &str, this: &V, args: &[V]) -> R<V> {
        let a = |i: usize| args.get(i).cloned().unwrap_or(V::Undef);
        match name {
            "gen.next" => self.step_sync(
                &self.gen_of(this, Brand::Sync, "Generator.prototype.next")?,
                Resume::Next(a(0)),
            ),
            "gen.return" => self.step_sync(
                &self.gen_of(this, Brand::Sync, "Generator.prototype.return")?,
                Resume::Return(a(0)),
            ),
            "gen.throw" => self.step_sync(
                &self.gen_of(this, Brand::Sync, "Generator.prototype.throw")?,
                Resume::Throw(a(0)),
            ),
            "helper.next" => self.step_sync(
                &self.gen_of(this, Brand::Helper, "Iterator Helper.prototype.next")?,
                Resume::Next(V::Undef),
            ),
            n if n.starts_with("list.next.") => self.list_next(this, n),
            "list.string" => {
                if this.is_nullish() {
                    return self.type_error("String.prototype[Symbol.iterator] called on null or undefined");
                }
                let chars = match super::value::wtf_of(this) {
                    Some(u) => code_points(&u),
                    None => self
                        .to_str(this)?
                        .chars()
                        .map(|c| V::Str(Str::from(c.to_string())))
                        .collect(),
                };
                Ok(self.list_iter(ListKind::String, Iter::List(chars.into_iter())))
            }
            "helper.return" => self.step_sync(
                &self.gen_of(this, Brand::Helper, "Iterator Helper.prototype.return")?,
                Resume::Return(V::Undef),
            ),
            "agen.next" => self.request_async(this, Resume::Next(a(0)), "AsyncGenerator.prototype.next"),
            "agen.return" => self.request_async(this, Resume::Return(a(0)), "AsyncGenerator.prototype.return"),
            "agen.throw" => self.request_async(this, Resume::Throw(a(0)), "AsyncGenerator.prototype.throw"),
            "agen.await-ok" | "agen.await-err" | "agen.return-ok" | "agen.return-err" => {
                self.async_settled(name, this, a(0))
            }
            _ => self.iterator_native(name, this, args),
        }
    }

    // ---- reading iterators -----------------------------------------------------------------------------------

    /// `GetIterator(v, sync)`: the object `v[Symbol.iterator]()` returns.
    pub fn get_iterator_object(&self, v: &V) -> R<V> {
        let m = if v.is_nullish() {
            V::Undef
        } else {
            self.get_str(v, "@@Symbol.iterator")?
        };
        if m.is_nullish() {
            // A string, array, map or set whose iterator is built in: an iterator object over its values.
            if let Some(list) = self.builtin_list(v) {
                let kind = match v {
                    V::Str(_) => ListKind::String,
                    V::Obj(o) => match &o.0.borrow().kind {
                        Kind::Wtf(_) => ListKind::String,
                        Kind::Map(_) => ListKind::Map,
                        Kind::Set(_) => ListKind::Set,
                        _ => ListKind::Array,
                    },
                    _ => ListKind::Array,
                };
                return Ok(self.list_iter(kind, list));
            }
            return self.type_error(format!("{} is not iterable", self.describe(v)));
        }
        let it = self.call_iterator_method(&m, v)?;
        if !matches!(it, V::Obj(_)) {
            return self.type_error("Result of the Symbol.iterator method is not an object");
        }
        Ok(it)
    }

    /// `m.call(v)` for a `Symbol.iterator` method `m`. A built-in list's own (`Array.prototype[Symbol.iterator]`,
    /// `Map.prototype.entries`) answers the values as a list here: the iterator is an object over them.
    pub(crate) fn call_iterator_method(&self, m: &V, v: &V) -> R<V> {
        let it = self.call(m, v.clone(), vec![])?;
        if matches!(m, V::Obj(f) if matches!(f.0.borrow().kind, Kind::Native(..))) {
            if let Some(list) = self.builtin_list(&it) {
                return self.list_iterator(list);
            }
        }
        Ok(it)
    }

    /// The values of a value whose iteration is built in: a string's characters, an array's items, a map's
    /// entries, a set's values.
    pub(crate) fn builtin_list(&self, v: &V) -> Option<Iter> {
        match v {
            V::Str(s) => Some(Iter::List(
                s.chars()
                    .map(|c| V::Str(Str::from(c.to_string())))
                    .collect::<Vec<_>>()
                    .into_iter(),
            )),
            V::Obj(o) => {
                let part = match &o.0.borrow().kind {
                    Kind::Array(_) => return Some(Iter::Array(o.clone(), 0)),
                    Kind::Wtf(u) => return Some(Iter::List(code_points(u).into_iter())),
                    Kind::Set(_) => Part::Values,
                    Kind::Map(_) => Part::Entries,
                    _ => return None,
                };
                Some(Iter::Coll(self.cursor(o, part)))
            }
            _ => None,
        }
    }

    /// The iterator a `for...of`, a spread or a destructuring reads `v` through.
    pub fn get_iter(&self, v: &V) -> R<Iter> {
        if let Some(list) = self.builtin_list(v) {
            return Ok(list);
        }
        if !matches!(v, V::Obj(_)) {
            return self.type_error(format!("{} is not iterable", self.describe(v)));
        }
        let it = self.get_iterator_object(v)?;
        let next = self.get_str(&it, "next")?;
        Ok(Iter::Obj { it, next, sync: false })
    }

    /// A `for...of` loop over `v`: `each` runs for every value; a `break`, `return` or `throw` out of it closes
    /// the iterator. With `aw`, a `for await` loop.
    #[inline]
    pub(crate) fn for_of(
        &self,
        v: &V,
        aw: bool,
        label: Option<&str>,
        scope: &Shared<Scope>,
        mut each: impl FnMut(V) -> R<()>,
    ) -> R<()> {
        // An array, the common case: its items by index, with nothing to close.
        if let (false, V::Obj(o)) = (aw, v) {
            if o.is_array() {
                let _held = self.held.hold(v);
                let mut at = 0;
                loop {
                    // In place, unless an item is a getter or a setter.
                    let fast = {
                        let d = o.0.borrow();
                        match &d.kind {
                            Kind::Array(items) if d.attrs.is_none() => Some(items.get(at).cloned()),
                            _ => None,
                        }
                    };
                    let item = match fast {
                        Some(item) => item,
                        None => self.array_item(o, at)?,
                    };
                    let Some(item) = item else {
                        return Ok(());
                    };
                    at += 1;
                    match each(item) {
                        Ok(()) => {}
                        Err(Ctl::Cont(l)) if super::compile::continues(&l, label) => {}
                        Err(Ctl::Brk(None)) => return Ok(()),
                        Err(e) => return Err(e),
                    }
                }
            }
        }
        let mut iter = if aw { self.get_async_iter(v)? } else { self.get_iter(v)? };
        let _held = self.held.hold_iter(&iter);
        // A `for await` stops the body between its steps, in the scope the loop is in.
        let _at = aw.then(|| self.held.at(scope));
        let mut guard = 0u64;
        loop {
            let item = if aw {
                self.iter_step_async(&mut iter)?
            } else {
                self.iter_step(&mut iter)?
            };
            let Some(item) = item else {
                return Ok(());
            };
            guard += 1;
            if guard > 50_000_000 {
                return self.unsupported("a loop ran more than 50 million times");
            }
            let flow = match each(item) {
                Ok(()) => continue,
                Err(Ctl::Cont(l)) if super::compile::continues(&l, label) => continue,
                Err(Ctl::Brk(None)) => Ok(()),
                Err(e) => Err(e),
            };
            return if aw {
                self.iter_close_async(&iter, flow)
            } else {
                self.iter_close(&iter, flow)
            };
        }
    }

    /// An array pattern's reading of `v`: `item(i, fetch)` for each of its `n` places, where `fetch` reads the
    /// next value, then `rest(collect)` when the pattern has a rest element. An iterator not read to its end is
    /// closed; one that failed while being read is not.
    #[allow(clippy::type_complexity)]
    pub(crate) fn destructure(
        &self,
        v: &V,
        n: usize,
        has_rest: bool,
        mut item: impl FnMut(usize, &mut dyn FnMut() -> R<V>) -> R<()>,
        rest: impl FnOnce(&mut dyn FnMut() -> R<Vec<V>>) -> R<()>,
    ) -> R<()> {
        let mut iter = self.get_iter(v)?;
        let _held = self.held.hold_iter(&iter);
        let mut done = false;
        let mut result = Ok(());
        for i in 0..n {
            let mut fetch = || -> R<V> {
                if done {
                    return Ok(V::Undef);
                }
                match self.iter_step(&mut iter) {
                    Ok(Some(x)) => Ok(x),
                    Ok(None) => {
                        done = true;
                        Ok(V::Undef)
                    }
                    Err(e) => {
                        done = true;
                        Err(e)
                    }
                }
            };
            if let Err(e) = item(i, &mut fetch) {
                result = Err(e);
                break;
            }
        }
        if result.is_ok() && has_rest {
            let mut collect = || -> R<Vec<V>> {
                let mut list = Vec::new();
                while !done {
                    match self.iter_step(&mut iter) {
                        Ok(Some(x)) => list.push(x),
                        Ok(None) => done = true,
                        Err(e) => {
                            done = true;
                            return Err(e);
                        }
                    }
                }
                Ok(list)
            };
            result = rest(&mut collect);
        }
        if done {
            return result;
        }
        self.iter_close(&iter, result)
    }

    /// For a pattern that is a property place (`o[k]` in `[o[k]] = list`), the object and key, worked out now.
    pub(crate) fn target_place(&self, pat: &super::ir::Pat, cx: &Cx) -> R<Option<(V, Str)>> {
        let super::ir::Pat::Target { t } = pat else {
            return Ok(None);
        };
        let E::Get { o, p, .. } = &**t else {
            return Ok(None);
        };
        let obj = self.eval(o, cx)?;
        let key = self.key(&self.eval(p, cx)?)?;
        Ok(Some((obj, key)))
    }

    /// `GetIterator(v, async)`: `v[Symbol.asyncIterator]()`, or its synchronous iterator, marked to be awaited.
    pub fn get_async_iter(&self, v: &V) -> R<Iter> {
        let m = if v.is_nullish() {
            V::Undef
        } else {
            self.get_str(v, "@@Symbol.asyncIterator")?
        };
        if m.is_nullish() {
            return Ok(match self.get_iter(v)? {
                Iter::Obj { it, next, .. } => Iter::Obj { it, next, sync: true },
                list => list,
            });
        }
        let it = self.call(&m, v.clone(), vec![])?;
        if !matches!(it, V::Obj(_)) {
            return self.type_error("Result of the Symbol.asyncIterator method is not an object");
        }
        let next = self.get_str(&it, "next")?;
        Ok(Iter::Obj { it, next, sync: false })
    }

    /// An iterator object over the values of a built-in list, for code that needs one (`yield*`, `Iterator.from`).
    fn list_iterator(&self, list: Iter) -> R<V> {
        Ok(self.list_iter(ListKind::Array, list))
    }

    /// The prototype of a kind of built-in list iterator: `next` and its `Symbol.toStringTag`, above them
    /// `Iterator.prototype`.
    fn list_iter_prototype(&self, kind: ListKind) -> O {
        let (name, tag, next) = kind.names();
        self.gen_intrinsic(name, Some(self.iterator_prototype()), |p| {
            self.builtin_method(p, "next", next, 0);
            put(p, "@@Symbol.toStringTag", V::str(tag), TAG);
        })
    }

    /// An array's, a map's, a set's or a string's iterator: what `values()`, `entries()`, `keys()` and
    /// `[Symbol.iterator]()` answer. It steps through `list` without a body of its own to run.
    pub(crate) fn list_iter(&self, kind: ListKind, list: Iter) -> V {
        let proto = self.list_iter_prototype(kind);
        let g = Rc::new(Gen {
            state: Cell::new(State::Suspended),
            brand: Brand::List,
            fiber: RefCell::new(None),
            suspender: Cell::new(None),
            input: RefCell::new(None),
            output: RefCell::new(None),
            depth: Cell::new(0),
            world: self.world,
            scope: None,
            roots: RefCell::new(Vec::new()),
            underlying: None,
            queue: RefCell::new(VecDeque::new()),
            held: Frames::default(),
            listing: Some(kind),
            list: RefCell::new(Some(list)),
        });
        V::Obj(O::new(Kind::Generator(g), Some(proto)))
    }

    /// The next value of a built-in list iterator `it`, when `next` is its kind's own: `None` when either is not.
    fn list_step(&self, it: &V, next: &V) -> Option<R<Option<V>>> {
        let kind = match &next.obj()?.0.borrow().kind {
            Kind::Native(n, None) => ListKind::of_next(n)?,
            _ => return None,
        };
        let g = match &it.obj()?.0.borrow().kind {
            Kind::Generator(g) if g.listing == Some(kind) => g.clone(),
            _ => return None,
        };
        let mut list = g.list.borrow_mut().take()?;
        let r = self.iter_step(&mut list);
        if matches!(r, Ok(Some(_))) {
            *g.list.borrow_mut() = Some(list);
        }
        Some(r)
    }

    /// `next()` of a built-in list iterator.
    fn list_next(&self, this: &V, native: &str) -> R<V> {
        let kind = ListKind::of_next(native);
        let found = match this.obj().map(|o| o.0.borrow()).as_deref().map(|d| &d.kind) {
            Some(Kind::Generator(g)) if kind.is_some() && g.listing == kind => Some(g.clone()),
            _ => None,
        };
        let g = match found {
            Some(g) => g,
            None => {
                let tag = kind.map_or("Iterator", |k| k.names().1);
                return self.type_error(format!("{tag}.prototype.next called on {}", self.describe(this)));
            }
        };
        let Some(mut list) = g.list.borrow_mut().take() else {
            return Ok(self.iter_result(V::Undef, true));
        };
        match self.iter_step(&mut list)? {
            Some(v) => {
                *g.list.borrow_mut() = Some(list);
                Ok(self.iter_result(v, false))
            }
            None => Ok(self.iter_result(V::Undef, true)),
        }
    }

    /// The next value, or `None` once the iterator is done.
    pub fn iter_step(&self, i: &mut Iter) -> R<Option<V>> {
        match i {
            Iter::Array(o, at) => {
                let fast = {
                    let d = o.0.borrow();
                    match &d.kind {
                        Kind::Array(items) if d.attrs.is_none() => Some(items.get(*at).cloned()),
                        _ => None,
                    }
                };
                let v = match fast {
                    Some(v) => v,
                    None => match self.array_item(o, *at)? {
                        Some(v) => Some(v),
                        None => Interp::typed_at(o, *at),
                    },
                };
                *at += 1;
                Ok(v)
            }
            Iter::List(l) => Ok(l.next()),
            Iter::Coll(c) => Ok(self.cursor_step(c)),
            Iter::Obj { it, next, .. } => {
                // A built-in list's own iterator gives its next value without a result object to read.
                if let Some(r) = self.list_step(it, next) {
                    return r;
                }
                let r = self.call(next, it.clone(), vec![])?;
                self.result_object(&r)?;
                if self.get_str(&r, "done")?.truthy() {
                    return Ok(None);
                }
                self.get_str(&r, "value").map(Some)
            }
        }
    }

    /// A step of `for await`: the result is awaited, and a synchronous iterator's value too.
    pub fn iter_step_async(&self, i: &mut Iter) -> R<Option<V>> {
        let Iter::Obj { it, next, sync } = i else {
            return match self.iter_step(i)? {
                Some(v) => self.await_any(v).map(Some),
                None => Ok(None),
            };
        };
        let mut r = self.call(next, it.clone(), vec![])?;
        if !*sync {
            r = self.await_any(r)?;
        }
        self.result_object(&r)?;
        let done = self.get_str(&r, "done")?.truthy();
        let value = self.get_str(&r, "value")?;
        if done {
            return Ok(None);
        }
        if *sync {
            return match self.await_any(value) {
                Ok(v) => Ok(Some(v)),
                // A rejected value closes the synchronous iterator it came from.
                Err(e) => {
                    let i = Iter::Obj {
                        it: it.clone(),
                        next: V::Undef,
                        sync: true,
                    };
                    self.close_iter(&i, Err(e), false).map(|()| None)
                }
            };
        }
        Ok(Some(value))
    }

    /// `IteratorClose`: a loop or a destructuring left `i` before it was done; `completion` is how it left.
    pub fn iter_close(&self, i: &Iter, completion: R<()>) -> R<()> {
        self.close_iter(i, completion, false)
    }

    /// `AsyncIteratorClose`, for `for await`.
    pub fn iter_close_async(&self, i: &Iter, completion: R<()>) -> R<()> {
        self.close_iter(i, completion, true)
    }

    fn close_iter(&self, i: &Iter, completion: R<()>, awaited: bool) -> R<()> {
        let Iter::Obj { it, sync, .. } = i else {
            return completion;
        };
        // A body being unwound runs nothing on its way out, not even an iterator's `return`.
        if matches!(completion, Err(Ctl::Abandon)) {
            return completion;
        }
        let threw = matches!(&completion, Err(Ctl::Throw(_)));
        let m = match self.get_str(it, "return") {
            Ok(m) => m,
            Err(e) => return if threw { completion } else { Err(e) },
        };
        if m.is_nullish() {
            return completion;
        }
        let r = self
            .call(&m, it.clone(), vec![])
            .and_then(|r| if awaited && !*sync { self.await_any(r) } else { Ok(r) });
        if threw {
            return completion;
        }
        let r = r?;
        self.result_object(&r)?;
        completion
    }
}

/// The code points of a string with a lone surrogate on, each as a string: a lone surrogate is one of its own.
pub(crate) fn code_points(u: &[u16]) -> Vec<V> {
    let mut out = Vec::with_capacity(u.len());
    let mut i = 0;
    while i < u.len() {
        let pair = (0xd800..0xdc00).contains(&u[i]) && u.get(i + 1).is_some_and(|l| (0xdc00..0xe000).contains(l));
        let n = if pair { 2 } else { 1 };
        out.push(V::from_units(&u[i..i + n]));
        i += n;
    }
    out
}
