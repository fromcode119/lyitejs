//! Promises and `async` functions, with JavaScript's job queue.
//!
//! `then` callbacks run as jobs, first in first out, as in JavaScript. One thing differs: an `async` function
//! continues past an `await` of a settled value at once instead of after the current job. Setup code (registering
//! components, loading modules) reaches the same state either way. An `await` of something that never settles
//! here (a timer, the network) stops the render with a clear message instead of waiting.

use crate::logic::jstr::Str;
use std::cell::RefCell;

use super::interp::{Ctl, Interp, R};
use super::value::{Kind, Slot, O, V};

#[derive(Clone)]
pub enum PState {
    Pending(Vec<Reaction>),
    Fulfilled(V),
    Rejected(V),
}

impl Jobs {
    pub fn trace(&self, out: &mut Vec<V>) {
        for j in self.0.borrow().iter() {
            match j {
                Job::Reaction(r, _, v) => {
                    r.trace(out);
                    out.push(v.clone());
                }
                Job::Adopt(o, a, b) => out.extend([V::Obj(o.clone()), a.clone(), b.clone()]),
                Job::Call(v) => out.push(v.clone()),
            }
        }
        for (_, _, f, args) in self.1.borrow().iter() {
            out.push(f.clone());
            out.extend(args.iter().cloned());
        }
    }
}

impl Reaction {
    fn trace(&self, out: &mut Vec<V>) {
        out.push(self.on_fulfilled.clone());
        out.push(self.on_rejected.clone());
        out.extend(self.derived.iter().map(|o| V::Obj(o.clone())));
    }
}

impl PState {
    pub fn trace(&self, out: &mut Vec<V>) {
        match self {
            PState::Pending(reactions) => reactions.iter().for_each(|r| r.trace(out)),
            PState::Fulfilled(v) | PState::Rejected(v) => out.push(v.clone()),
        }
    }

    /// The outcome, once there is one.
    pub fn settled(&self) -> Option<Result<V, V>> {
        match self {
            PState::Pending(_) => None,
            PState::Fulfilled(v) => Some(Ok(v.clone())),
            PState::Rejected(e) => Some(Err(e.clone())),
        }
    }
}

/// What runs when a promise settles: the two callbacks of a `then`, and the promise that `then` returned.
#[derive(Clone)]
pub struct Reaction {
    on_fulfilled: V,
    on_rejected: V,
    derived: Option<O>,
}

pub enum Job {
    Reaction(Reaction, bool, V),
    /// `thenable.then(resolve, reject)` for a promise being resolved with a thenable.
    Adopt(O, V, V),
    Call(V),
}

/// A `setTimeout` not yet run: when it is due, its id, the function and its arguments.
pub type Timer = (f64, u64, V, Vec<V>);

#[derive(Default)]
pub struct Jobs(
    pub RefCell<std::collections::VecDeque<Job>>,
    /// `setTimeout` callbacks not yet run: when they are due, the order they were set in, the id, the function and
    /// its arguments. They run when something awaits and nothing else is queued, earliest first, without waiting.
    pub RefCell<Vec<Timer>>,
    /// The next timer id, and the time of the last timer that ran.
    pub std::cell::Cell<u64>,
    pub std::cell::Cell<f64>,
);

/// Jobs one render may run, so a promise loop cannot spin forever.
const MAX_JOBS: usize = 1_000_000;

impl<'p> Interp<'p> {
    pub fn promise_prototype(&self) -> O {
        self.promise_proto()
    }

    fn promise_proto(&self) -> O {
        self.cached_proto("Promise.prototype", |p| {
            p.set_own("then", self.native("promise.then"));
            p.set_own("catch", self.native("promise.catch"));
            p.set_own("finally", self.native("promise.finally"));
        })
    }

    pub fn new_promise(&self) -> O {
        O::new(Kind::Promise(PState::Pending(Vec::new())), Some(self.promise_proto()))
    }

    pub fn is_promise(v: &V) -> bool {
        matches!(
            v.obj().map(|o| matches!(o.0.borrow().kind, Kind::Promise(_))),
            Some(true)
        )
    }

    fn state_of(o: &O) -> Option<PState> {
        match &o.0.borrow().kind {
            Kind::Promise(s) => Some(s.clone()),
            _ => None,
        }
    }

    /// Settles a pending promise and queues what was waiting on it.
    fn settle(&self, p: &O, fulfilled: bool, value: V) {
        let reactions = {
            let mut d = p.0.borrow_mut();
            let Kind::Promise(state) = &mut d.kind else { return };
            let PState::Pending(list) = state else { return };
            let list = std::mem::take(list);
            *state = if fulfilled {
                PState::Fulfilled(value.clone())
            } else {
                PState::Rejected(value.clone())
            };
            list
        };
        for r in reactions {
            self.jobs
                .0
                .borrow_mut()
                .push_back(Job::Reaction(r, fulfilled, value.clone()));
        }
    }

    /// The promise resolve function: adopts a thenable, else fulfils.
    pub fn resolve_promise(&self, p: &O, value: V) -> R<()> {
        if let V::Obj(v) = &value {
            if v.ptr_eq(p) {
                let e = self.error("TypeError", "Chaining cycle detected for promise");
                self.settle(p, false, e);
                return Ok(());
            }
            // A thenable, a promise included, is adopted in a job of its own, which calls its `then`: resolving with
            // a promise takes two jobs longer than with a plain value, as in JavaScript.
            let then = match self.get_str(&value, "then") {
                Ok(t) => t,
                Err(Ctl::Throw(e)) if !self.is_unsupported(&e) => {
                    self.settle(p, false, e);
                    return Ok(());
                }
                Err(e) => return Err(e),
            };
            if then.type_of() == "function" {
                self.jobs
                    .0
                    .borrow_mut()
                    .push_back(Job::Adopt(p.clone(), value.clone(), then));
                return Ok(());
            }
        }
        self.settle(p, true, value);
        Ok(())
    }

    pub fn reject_promise(&self, p: &O, reason: V) {
        self.settle(p, false, reason);
    }

    fn add_reaction(&self, p: &O, r: Reaction) {
        let state = Self::state_of(p);
        match state {
            Some(PState::Pending(_)) => {
                if let Kind::Promise(PState::Pending(list)) = &mut p.0.borrow_mut().kind {
                    list.push(r);
                }
            }
            Some(PState::Fulfilled(v)) => self.jobs.0.borrow_mut().push_back(Job::Reaction(r, true, v)),
            Some(PState::Rejected(v)) => self.jobs.0.borrow_mut().push_back(Job::Reaction(r, false, v)),
            None => {}
        }
    }

    pub fn resolved(&self, v: V) -> R<V> {
        if Self::is_promise(&v) {
            return Ok(v);
        }
        let p = self.new_promise();
        self.resolve_promise(&p, v)?;
        Ok(V::Obj(p))
    }

    pub fn rejected(&self, v: V) -> V {
        let p = self.new_promise();
        self.reject_promise(&p, v);
        V::Obj(p)
    }

    /// Runs queued jobs until none are left, or until `until` has settled.
    pub fn run_jobs(&self, until: Option<&O>) -> R<()> {
        let mut ran = 0usize;
        loop {
            if let Some(p) = until {
                if !matches!(Self::state_of(p), Some(PState::Pending(_))) {
                    return Ok(());
                }
            }
            let job = self.jobs.0.borrow_mut().pop_front();
            let Some(job) = job else {
                // Something awaits and nothing is queued: the earliest timer is what it waits for. A server has
                // nobody to make wait, so the timer runs now, and the clock of the timers moves to its time.
                if until.is_some() {
                    let next = {
                        let mut timers = self.jobs.1.borrow_mut();
                        let at = (0..timers.len()).min_by(|&a, &b| {
                            (timers[a].0, timers[a].1)
                                .partial_cmp(&(timers[b].0, timers[b].1))
                                .unwrap_or(std::cmp::Ordering::Equal)
                        });
                        at.map(|i| timers.remove(i))
                    };
                    if let Some((due, _, f, args)) = next {
                        // A timer is a job like any other: a page that sets timers without end stops at the cap.
                        ran += 1;
                        if ran > MAX_JOBS {
                            return self.unsupported("more than a million promise jobs and timers in one render");
                        }
                        self.jobs.3.set(due);
                        self.call(&f, V::Undef, args)?;
                        continue;
                    }
                }
                return Ok(());
            };
            ran += 1;
            if ran > MAX_JOBS {
                return self.unsupported("more than a million promise jobs in one render");
            }
            match job {
                Job::Reaction(r, fulfilled, value) => {
                    let handler = if fulfilled { &r.on_fulfilled } else { &r.on_rejected };
                    if handler.type_of() != "function" {
                        if let Some(d) = &r.derived {
                            if fulfilled {
                                self.resolve_promise(d, value)?;
                            } else {
                                self.reject_promise(d, value);
                            }
                        }
                        continue;
                    }
                    match self.call(handler, V::Undef, vec![value]) {
                        Ok(v) => {
                            if let Some(d) = &r.derived {
                                self.resolve_promise(d, v)?;
                            }
                        }
                        Err(Ctl::Throw(e)) if !self.is_unsupported(&e) => {
                            if let Some(d) = &r.derived {
                                self.reject_promise(d, e);
                            }
                        }
                        Err(e) => return Err(e),
                    }
                }
                Job::Adopt(p, thenable, then) => {
                    // A promise whose `then` is the built-in one: its reaction settles `p`, without the two
                    // resolving functions and the promise `then` would make for nothing to read.
                    let builtin =
                        matches!(&then, V::Obj(f) if matches!(f.0.borrow().kind, Kind::Native("promise.then", _)));
                    if builtin && Self::is_promise(&thenable) {
                        if let V::Obj(t) = &thenable {
                            let r = Reaction {
                                on_fulfilled: V::Undef,
                                on_rejected: V::Undef,
                                derived: Some(p.clone()),
                            };
                            self.add_reaction(t, r);
                        }
                        continue;
                    }
                    let res = V::Obj(O::new(
                        Kind::Native("promise.resolve-fn", Some(V::Obj(p.clone()))),
                        None,
                    ));
                    let rej = V::Obj(O::new(Kind::Native("promise.reject-fn", Some(V::Obj(p.clone()))), None));
                    match self.call(&then, thenable, vec![res, rej]) {
                        Ok(_) => {}
                        Err(Ctl::Throw(e)) if !self.is_unsupported(&e) => self.reject_promise(&p, e),
                        Err(e) => return Err(e),
                    }
                }
                Job::Call(f) => {
                    self.call(&f, V::Undef, vec![])?;
                }
            }
        }
    }

    /// `await value`: the value once it has settled; a rejection is thrown.
    pub fn await_value(&self, v: V) -> R<V> {
        let p = match &v {
            V::Obj(o) if Self::is_promise(&v) => o.clone(),
            V::Obj(_) if self.get_str(&v, "then")?.type_of() == "function" => match self.resolved_thenable(v)? {
                V::Obj(o) => o,
                other => return Ok(other),
            },
            _ => return Ok(v),
        };
        self.run_jobs(Some(&p))?;
        match Self::state_of(&p) {
            Some(PState::Fulfilled(x)) => Ok(x),
            Some(PState::Rejected(x)) => Err(Ctl::Throw(x)),
            _ => self.unsupported("await of something that does not settle while rendering (a timer or the network)"),
        }
    }

    fn resolved_thenable(&self, v: V) -> R<V> {
        let p = self.new_promise();
        self.resolve_promise(&p, v)?;
        Ok(V::Obj(p))
    }

    /// The result of calling an `async` function: its body ran to the end (or threw) already.
    pub fn async_result(&self, result: R<V>) -> R<V> {
        match result {
            Ok(v) => self.resolved(v),
            Err(Ctl::Throw(e)) if !self.is_unsupported(&e) => Ok(self.rejected(e)),
            Err(e) => Err(e),
        }
    }

    pub fn construct_promise(&self, args: &[V]) -> R<V> {
        let executor = args.first().cloned().unwrap_or(V::Undef);
        if executor.type_of() != "function" {
            return self.type_error("Promise resolver is not a function");
        }
        let p = self.new_promise();
        let res = V::Obj(O::new(
            Kind::Native("promise.resolve-fn", Some(V::Obj(p.clone()))),
            None,
        ));
        let rej = V::Obj(O::new(Kind::Native("promise.reject-fn", Some(V::Obj(p.clone()))), None));
        match self.call(&executor, V::Undef, vec![res, rej]) {
            Ok(_) => {}
            Err(Ctl::Throw(e)) if !self.is_unsupported(&e) => self.reject_promise(&p, e),
            Err(e) => return Err(e),
        }
        Ok(V::Obj(p))
    }

    fn then(&self, this: &V, on_fulfilled: V, on_rejected: V) -> R<V> {
        let Some(p) = this.obj().filter(|_| Self::is_promise(this)).cloned() else {
            return self.type_error("Promise.prototype.then called on a value that is not a promise");
        };
        let derived = self.new_promise();
        self.add_reaction(
            &p,
            Reaction {
                on_fulfilled,
                on_rejected,
                derived: Some(derived.clone()),
            },
        );
        Ok(V::Obj(derived))
    }

    /// A combinator (`all`, `allSettled`, `race`, `any`) over promises that settle now or through queued jobs.
    fn combine(&self, name: &str, list: Vec<V>) -> R<V> {
        let mut promises = Vec::with_capacity(list.len());
        for v in list {
            promises.push(match self.resolved(v)? {
                V::Obj(o) => o,
                _ => unreachable!(),
            });
        }
        let out = self.new_promise();
        let mut pending: Vec<O> = promises.clone();
        // Settle as JavaScript would, running jobs while any input is still pending.
        loop {
            let states: Vec<PState> = promises.iter().map(|p| Self::state_of(p).unwrap()).collect();
            let done = |s: &PState| !matches!(s, PState::Pending(_));
            let finished = match name {
                "race" => states.iter().position(done).map(|i| match &states[i] {
                    PState::Fulfilled(v) => (true, v.clone()),
                    PState::Rejected(v) => (false, v.clone()),
                    _ => unreachable!(),
                }),
                "all" => {
                    if let Some(PState::Rejected(v)) = states.iter().find(|s| matches!(s, PState::Rejected(_))) {
                        Some((false, v.clone()))
                    } else if states.iter().all(done) {
                        Some((
                            true,
                            self.array(
                                states
                                    .iter()
                                    .map(|s| {
                                        if let PState::Fulfilled(v) = s {
                                            v.clone()
                                        } else {
                                            V::Undef
                                        }
                                    })
                                    .collect(),
                            ),
                        ))
                    } else {
                        None
                    }
                }
                "any" => {
                    if let Some(PState::Fulfilled(v)) = states.iter().find(|s| matches!(s, PState::Fulfilled(_))) {
                        Some((true, v.clone()))
                    } else if states.iter().all(done) {
                        Some((false, self.error("AggregateError", "All promises were rejected")))
                    } else {
                        None
                    }
                }
                _ => {
                    if states.iter().all(done) {
                        let items = states
                            .iter()
                            .map(|s| {
                                let o = O::new(Kind::Plain, None);
                                match s {
                                    PState::Fulfilled(v) => {
                                        o.set_own("status", V::str("fulfilled"));
                                        o.set_own("value", v.clone());
                                    }
                                    PState::Rejected(v) => {
                                        o.set_own("status", V::str("rejected"));
                                        o.set_own("reason", v.clone());
                                    }
                                    _ => {}
                                }
                                V::Obj(o)
                            })
                            .collect();
                        Some((true, self.array(items)))
                    } else {
                        None
                    }
                }
            };
            if let Some((ok, v)) = finished {
                if ok {
                    self.resolve_promise(&out, v)?;
                } else {
                    self.reject_promise(&out, v);
                }
                return Ok(V::Obj(out));
            }
            pending.retain(|p| matches!(Self::state_of(p), Some(PState::Pending(_))));
            // Nothing left to wait on and no outcome (`Promise.race([])`): it stays pending, as in JavaScript.
            let Some(first) = pending.first().cloned() else {
                return Ok(V::Obj(out));
            };
            let before = self.jobs.0.borrow().len();
            self.run_jobs(Some(&first))?;
            if matches!(Self::state_of(&first), Some(PState::Pending(_))) && before == 0 {
                return self.unsupported(format!(
                    "Promise.{name} of something that does not settle while rendering"
                ));
            }
        }
    }

    pub fn promise_native(&self, name: &str, this: &V, args: &[V]) -> R<V> {
        let a = |i: usize| args.get(i).cloned().unwrap_or(V::Undef);
        match name {
            "promise.then" => self.then(this, a(0), a(1)),
            "promise.catch" => self.then(this, V::Undef, a(0)),
            "promise.finally" => {
                let f = a(0);
                if f.type_of() != "function" {
                    return self.then(this, f.clone(), f);
                }
                let pass = V::Obj(O::new(Kind::Native("promise.finally-pass", Some(f.clone())), None));
                let fail = V::Obj(O::new(Kind::Native("promise.finally-fail", Some(f)), None));
                self.then(this, pass, fail)
            }
            // A `finally` callback runs, then the value (or the rejection) passes through unchanged.
            "promise.finally-pass" | "promise.finally-fail" => {
                let r = self.call(this, V::Undef, vec![])?;
                let r = self.await_value(r)?;
                let _ = r;
                if name == "promise.finally-pass" {
                    Ok(a(0))
                } else {
                    Err(Ctl::Throw(a(0)))
                }
            }
            "promise.resolve-fn" => {
                if let Some(p) = this.obj() {
                    if matches!(Self::state_of(p), Some(PState::Pending(_))) {
                        self.resolve_promise(p, a(0))?;
                    }
                }
                Ok(V::Undef)
            }
            "promise.reject-fn" => {
                if let Some(p) = this.obj() {
                    if matches!(Self::state_of(p), Some(PState::Pending(_))) {
                        self.reject_promise(p, a(0));
                    }
                }
                Ok(V::Undef)
            }
            "Promise.resolve" => self.resolved(a(0)),
            "Promise.reject" => Ok(self.rejected(a(0))),
            "Promise.all" | "Promise.allSettled" | "Promise.race" | "Promise.any" => {
                let list = self.iterate(&a(0))?;
                self.combine(&name[8..], list)
            }
            "queueMicrotask" => {
                self.jobs.0.borrow_mut().push_back(Job::Call(a(0)));
                Ok(V::Undef)
            }
            "setTimeout" => {
                if a(0).type_of() != "function" {
                    return self.type_error("The \"callback\" argument must be of type function.");
                }
                let delay = match a(1) {
                    V::Undef => 0.0,
                    d => d.num(),
                };
                let delay = if delay.is_finite() && delay >= 1.0 {
                    delay.min(2147483647.0)
                } else {
                    1.0
                };
                let id = self.jobs.2.get() + 1;
                self.jobs.2.set(id);
                let due = self.jobs.3.get() + delay;
                self.jobs
                    .1
                    .borrow_mut()
                    .push((due, id, a(0), args.iter().skip(2).cloned().collect()));
                Ok(V::Num(id as f64))
            }
            "clearTimeout" => {
                if let V::Num(id) = a(0) {
                    self.jobs.1.borrow_mut().retain(|t| t.1 as f64 != id);
                }
                Ok(V::Undef)
            }
            _ => self.unsupported(name),
        }
    }
}

/// A slot that reads as an export of a module namespace.
pub fn ns_slot(getter: V) -> Slot {
    Slot::Accessor(Some(getter), None)
}

pub fn ns_key(module: &str, export: &str) -> V {
    V::Str(Str::from(format!("{module}\u{0}{export}")))
}
