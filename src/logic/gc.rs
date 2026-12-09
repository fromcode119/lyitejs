//! Frees what renders leave behind in a long-lived world.
//!
//! Collecting runs no script and borrows no object mutably while it reads one, so it reads objects with
//! [`SealCell::peek`].
//!
//! Values are reference counted, which frees most garbage at once, but not a cycle: a closure keeps the scope it
//! was created in, and that scope keeps the closure. Between renders everything still reachable from the world
//! (module values, natives, the root scope, React's caches) is marked; every other registered object and scope is
//! emptied, which breaks its cycles so reference counting frees it. Nothing runs during a render.
//!
//! A `WeakMap` or `WeakSet` does not keep its keys: an entry's value is reached only once its key is reached some
//! other way, and the entries whose keys were not are dropped, as JavaScript does. A library that caches per object
//! in one (a theme processed once per theme object) would otherwise keep every render's objects.

use super::sealed::{SealCell, Shared};
use std::rc::Rc;

use super::interp::Interp;
use super::value::{Data, Heap, Kind, Scope, Slot, NO_SLOT, O, V};

impl Interp<'_> {
    /// Marks from the world's roots and empties the rest of `heap`. Returns how many objects and scopes were freed.
    pub fn collect(&self, heap: &Heap) -> usize {
        self.unwind_abandoned();
        let mut values: Vec<V> = Vec::new();
        let mut scopes: Vec<Shared<Scope>> = vec![self.root.clone()];
        self.roots(&mut values);

        // A new number for this collection: whatever carries it in `mark` has been reached.
        let epoch = heap.epoch.get().wrapping_add(1).max(1);
        heap.epoch.set(epoch);
        let epoch = &Marks::new(epoch);
        let weak: Vec<O> = heap.weak.borrow().iter().filter_map(|w| w.upgrade()).map(O).collect();
        let is_weak = |o: &O| weak.iter().any(|w| w.ptr_eq(o));
        // The weak containers reached so far, and how many of each one's entries have been reached.
        let mut reached_weak: Vec<O> = Vec::new();
        loop {
            if let Some(v) = values.pop() {
                let V::Obj(o) = v else { continue };
                let d = unsafe { o.0.peek() };
                if epoch.mark(&o.0, &*d) {
                    continue;
                }
                if !weak.is_empty() && matches!(d.kind, Kind::Map(_) | Kind::Set(_)) && is_weak(&o) {
                    for slot in d.props.values() {
                        match slot {
                            Slot::Data(v) => values.push(v.clone()),
                            Slot::Accessor(g, s) => values.extend(g.iter().chain(s.iter()).cloned()),
                        }
                    }
                    values.extend(d.proto.iter().map(|p| V::Obj(p.clone())));
                    reached_weak.push(o.clone());
                    continue;
                }
                for slot in d.props.values() {
                    match slot {
                        Slot::Data(v) => push(&mut values, v, epoch),
                        Slot::Accessor(g, s) => g.iter().chain(s.iter()).for_each(|v| push(&mut values, v, epoch)),
                    }
                }
                if let Some(p) = &d.proto {
                    push_object(&mut values, p, epoch);
                }
                match &d.kind {
                    Kind::Array(items) => items.iter().for_each(|v| push(&mut values, v, epoch)),
                    Kind::Set(items) => items.iter().for_each(|v| push(&mut values, v, epoch)),
                    Kind::Map(pairs) => pairs.iter().for_each(|(k, v)| {
                        push(&mut values, k, epoch);
                        push(&mut values, v, epoch);
                    }),
                    Kind::Func(c) => {
                        push_scope(&mut scopes, &c.env, epoch);
                        c.this.iter().for_each(|v| push(&mut values, v, epoch));
                        c.home.iter().for_each(|h| push_object(&mut values, h, epoch));
                    }
                    Kind::Class(c) => {
                        push_scope(&mut scopes, &c.env, epoch);
                        c.parent.iter().for_each(|v| push(&mut values, v, epoch));
                        push_object(&mut values, &c.prototype, epoch);
                    }
                    Kind::Native(_, Some(v)) | Kind::Prim(v) => push(&mut values, v, epoch),
                    Kind::Bound(b) => {
                        let (f, this, args) = &**b;
                        push(&mut values, f, epoch);
                        push(&mut values, this, epoch);
                        args.iter().for_each(|v| push(&mut values, v, epoch));
                    }
                    Kind::Proxy(p) => {
                        let (t, h) = &**p;
                        push(&mut values, t, epoch);
                        push(&mut values, h, epoch);
                    }
                    Kind::Promise(state) => state.trace(&mut values),
                    Kind::Regex(rx) => {
                        if let super::value::LastIndex::Value(last) = &rx.last {
                            values.push((**last).clone())
                        }
                    }
                    Kind::Generator(g) => g.trace(&mut values, &mut scopes),
                    Kind::Bytes(b) => match &**b {
                        super::typed::Bytes::Array(v) | super::typed::Bytes::Data(v) => {
                            push_object(&mut values, &v.buffer, epoch)
                        }
                        super::typed::Bytes::Buffer(_) => {}
                    },
                    Kind::Intl(s) => s.format.borrow().iter().for_each(|v| push(&mut values, v, epoch)),
                    _ => {}
                }
                continue;
            }
            if let Some(s) = scopes.pop() {
                if epoch.mark(&s, &*s) {
                    continue;
                }
                s.slots
                    .borrow()
                    .iter()
                    .flatten()
                    .for_each(|v| push(&mut values, v, epoch));
                s.extra.borrow().iter().for_each(|(_, v)| push(&mut values, v, epoch));
                if let Some(p) = &s.parent {
                    push_scope(&mut scopes, p, epoch);
                }
                continue;
            }
            // An entry whose key is now reached keeps its value; marking that may reach more keys.
            for w in &reached_weak {
                if let Kind::Map(pairs) = &w.0.borrow().kind {
                    for (k, v) in pairs.iter() {
                        if reached(k, epoch) && !reached(v, epoch) {
                            values.push(v.clone());
                        }
                    }
                }
            }
            if values.is_empty() {
                break;
            }
        }
        for w in &reached_weak {
            // Decided before the container is borrowed to change it, since a key may be the container itself.
            let keep: Vec<bool> = match &w.0.borrow().kind {
                Kind::Map(pairs) => pairs.iter().map(|(k, _)| reached(k, epoch)).collect(),
                Kind::Set(items) => items.iter().map(|k| reached(k, epoch)).collect(),
                _ => continue,
            };
            if keep.iter().all(|&k| k) {
                continue;
            }
            let mut keep = keep.into_iter();
            match &mut w.0.borrow_mut().kind {
                Kind::Map(pairs) => pairs.retain(|_| keep.next().unwrap_or(true)),
                Kind::Set(items) => items.retain(|_| keep.next().unwrap_or(true)),
                _ => {}
            }
        }
        heap.weak.borrow_mut().retain(|w| w.strong_count() > 0);

        // A generator nothing reaches, stopped part way, has its body unwound before anything is emptied: its frames
        // give up what they hold while it is all still whole.
        let stopped: Vec<Rc<super::generator::Gen>> = heap
            .objects
            .borrow()
            .entries()
            .filter_map(|(_, w)| {
                let o = w.upgrade()?;
                let d = unsafe { o.peek() };
                match &d.kind {
                    Kind::Generator(g) if !epoch.reached(&o, &*d) => Some(g.clone()),
                    _ => None,
                }
            })
            .collect();
        for g in &stopped {
            self.unwind_unreachable(g);
        }
        drop(stopped);
        // What those bodies let go of may have been the last hold on other stopped generators.
        self.unwind_abandoned();

        // Empty the unreachable, holding what comes out until no registry is borrowed, then let it all drop: each
        // object and scope gives its place back as it goes. What comes out is moved, not dropped, so whatever held
        // an emptied object still does until then. A place whose owner was freed while its registry was busy is
        // given back here.
        let mut garbage = Vec::new();
        let mut freed = 0;
        {
            let mut objects = heap.objects.borrow_mut();
            let mut dead = Vec::new();
            for (i, w) in objects.entries() {
                let Some(o) = w.upgrade() else {
                    dead.push(i);
                    continue;
                };
                if epoch.reached(&o, &*unsafe { o.peek() }) {
                    continue;
                }
                let mut d = o.borrow_mut();
                garbage.push((
                    std::mem::replace(&mut d.kind, Kind::Plain),
                    std::mem::take(&mut d.props),
                    d.proto.take(),
                ));
                freed += 1;
            }
            dead.into_iter().for_each(|i| objects.release(i));
        }
        let mut scope_garbage = Vec::new();
        {
            let mut registry = heap.scopes.borrow_mut();
            let mut dead = Vec::new();
            for (i, w) in registry.entries() {
                let Some(s) = w.upgrade() else {
                    dead.push(i);
                    continue;
                };
                if epoch.reached(&s, &*s) {
                    continue;
                }
                scope_garbage.push((
                    std::mem::take(&mut *s.slots.borrow_mut()),
                    std::mem::take(&mut *s.extra.borrow_mut()),
                ));
                freed += 1;
            }
            dead.into_iter().for_each(|i| registry.release(i));
        }
        drop(garbage);
        drop(scope_garbage);
        freed
    }
}

impl Interp<'_> {
    /// Seals ([`super::sealed`]) every object, scope and string reachable from the world's roots, so that the
    /// renders after this one take and let go of them without writing their memory. Called once the world has
    /// evaluated its modules: what is reachable then is what every render reads. Returns how many objects and
    /// scopes were sealed.
    pub fn seal(&self, heap: &Heap) -> usize {
        let mut values: Vec<V> = Vec::new();
        let mut scopes: Vec<Shared<Scope>> = vec![self.root.clone()];
        self.roots(&mut values);
        let mut sealed = 0;
        loop {
            if let Some(v) = values.pop() {
                let o = match v {
                    V::Str(s) => {
                        s.seal();
                        continue;
                    }
                    V::Obj(o) if !Shared::is_sealed(&o.0) => o,
                    _ => continue,
                };
                Shared::seal(&o.0);
                SealCell::seal(&o.0);
                sealed += 1;
                let d = o.0.borrow();
                for (k, slot) in d.props.iter() {
                    k.seal();
                    match slot {
                        Slot::Data(v) => values.push(v.clone()),
                        Slot::Accessor(g, s) => values.extend(g.iter().chain(s.iter()).cloned()),
                    }
                }
                values.extend(d.proto.iter().map(|p| V::Obj(p.clone())));
                match &d.kind {
                    Kind::Array(items) => values.extend(items.iter().cloned()),
                    Kind::Set(items) => values.extend(items.iter().cloned()),
                    Kind::Map(pairs) => pairs.iter().for_each(|(k, v)| values.extend([k.clone(), v.clone()])),
                    Kind::Func(c) => {
                        Shared::seal(c);
                        Shared::seal(&c.func);
                        scopes.push(c.env.clone());
                        values.extend(c.this.iter().cloned());
                        values.extend(c.home.iter().map(|h| V::Obj(h.clone())));
                    }
                    Kind::Class(c) => {
                        Shared::seal(c);
                        Shared::seal(&c.cls);
                        c.name.seal();
                        scopes.push(c.env.clone());
                        values.extend(c.parent.iter().cloned());
                        values.push(V::Obj(c.prototype.clone()));
                    }
                    Kind::Native(_, Some(v)) | Kind::Prim(v) => values.push(v.clone()),
                    Kind::Bound(b) => {
                        let (f, this, args) = &**b;
                        values.extend([f.clone(), this.clone()]);
                        values.extend(args.iter().cloned());
                    }
                    Kind::Proxy(p) => {
                        let (t, h) = &**p;
                        values.extend([t.clone(), h.clone()]);
                    }
                    Kind::Promise(state) => state.trace(&mut values),
                    Kind::Regex(rx) => {
                        values.extend([V::Str(rx.src.clone()), V::Str(rx.flags.clone())]);
                        if let super::value::LastIndex::Value(last) = &rx.last {
                            values.push((**last).clone())
                        }
                    }
                    Kind::Generator(g) => g.trace(&mut values, &mut scopes),
                    Kind::Bytes(b) => match &**b {
                        super::typed::Bytes::Array(v) | super::typed::Bytes::Data(v) => {
                            values.push(V::Obj(v.buffer.clone()))
                        }
                        super::typed::Bytes::Buffer(_) => {}
                    },
                    Kind::Intl(s) => values.extend(s.format.borrow().iter().cloned()),
                    _ => {}
                }
                continue;
            }
            if let Some(s) = scopes.pop() {
                if Shared::is_sealed(&s) {
                    continue;
                }
                Shared::seal(&s);
                Shared::seal(&s.layout);
                s.slots.seal();
                s.extra.seal();
                sealed += 1;
                values.extend(s.slots.borrow().iter().flatten().cloned());
                for (name, v) in s.extra.borrow().iter() {
                    name.seal();
                    values.push(v.clone());
                }
                scopes.extend(s.parent.iter().cloned());
                continue;
            }
            break;
        }
        super::props::seal_shapes_and_keys();
        heap.sealed.set(true);
        sealed
    }
}

/// Pushes `v` to be marked when it is an object not reached yet.
#[inline]
fn push(values: &mut Vec<V>, v: &V, epoch: &Marks) {
    if let V::Obj(o) = v {
        push_object(values, o, epoch);
    }
}

#[inline]
fn push_object(values: &mut Vec<V>, o: &O, epoch: &Marks) {
    if !epoch.reached(&o.0, &*unsafe { o.0.peek() }) {
        values.push(V::Obj(o.clone()));
    }
}

#[inline]
fn push_scope(scopes: &mut Vec<Shared<Scope>>, s: &Shared<Scope>, epoch: &Marks) {
    if !epoch.reached(s, &**s) {
        scopes.push(s.clone());
    }
}

/// Whether a collection has reached `v`: a value that is not an object is never collected.
fn reached(v: &V, epoch: &Marks) -> bool {
    match v {
        V::Obj(o) => epoch.reached(&o.0, &*unsafe { o.0.peek() }),
        _ => true,
    }
}

/// What one collection has reached. An unsealed object or scope carries the collection's number in its `mark`; a
/// sealed one is remembered here instead, by its place in the heap (or its address, when it has no place), so that
/// collecting writes nothing to it either.
struct Marks {
    epoch: u32,
    /// One bit per heap place: objects', then scopes'.
    places: [std::cell::RefCell<Vec<u64>>; 2],
    unplaced: std::cell::RefCell<std::collections::HashSet<usize, foldhash::fast::FixedState>>,
}

/// An object's data or a scope: what the collector marks.
trait Marked {
    /// Which of [`Marks::places`] holds its place.
    const WHICH: usize;
    fn mark(&self) -> &std::cell::Cell<u32>;
    fn place(&self) -> u32;
}

impl Marked for Data {
    const WHICH: usize = 0;
    #[inline]
    fn mark(&self) -> &std::cell::Cell<u32> {
        &self.mark
    }
    #[inline]
    fn place(&self) -> u32 {
        self.slot()
    }
}

impl Marked for Scope {
    const WHICH: usize = 1;
    #[inline]
    fn mark(&self) -> &std::cell::Cell<u32> {
        &self.mark
    }
    #[inline]
    fn place(&self) -> u32 {
        self.slot.get()
    }
}

impl Marks {
    fn new(epoch: u32) -> Marks {
        Marks {
            epoch,
            places: Default::default(),
            unplaced: Default::default(),
        }
    }

    /// Whether `x`, holding `m`, has been reached.
    #[inline]
    fn reached<T, M: Marked>(&self, x: &Shared<T>, m: &M) -> bool {
        if !Shared::is_sealed(x) {
            return m.mark().get() == self.epoch;
        }
        match m.place() {
            NO_SLOT => self.unplaced.borrow().contains(&(Shared::as_ptr(x) as usize)),
            p => {
                let bits = self.places[M::WHICH].borrow();
                bits.get(p as usize / 64).is_some_and(|w| w & (1 << (p % 64)) != 0)
            }
        }
    }

    /// Marks `x`, holding `m`, reached; whether it already was.
    #[inline]
    fn mark<T, M: Marked>(&self, x: &Shared<T>, m: &M) -> bool {
        if !Shared::is_sealed(x) {
            return m.mark().replace(self.epoch) == self.epoch;
        }
        match m.place() {
            NO_SLOT => !self.unplaced.borrow_mut().insert(Shared::as_ptr(x) as usize),
            p => {
                let mut bits = self.places[M::WHICH].borrow_mut();
                let at = p as usize / 64;
                if bits.len() <= at {
                    bits.resize(at + 1, 0);
                }
                let bit = 1 << (p % 64);
                let was = bits[at] & bit != 0;
                bits[at] |= bit;
                was
            }
        }
    }
}
