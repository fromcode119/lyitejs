//! Frees what renders leave behind in a long-lived world.
//!
//! Values are reference counted, which frees most garbage at once, but not a cycle: a closure keeps the scope it
//! was created in, and that scope keeps the closure. Between renders everything still reachable from the world
//! (module values, natives, the root scope, React's caches) is marked; every other registered object and scope is
//! emptied, which breaks its cycles so reference counting frees it. Nothing runs during a render.
//!
//! A `WeakMap` or `WeakSet` does not keep its keys: an entry's value is reached only once its key is reached some
//! other way, and the entries whose keys were not are dropped, as JavaScript does. A library that caches per object
//! in one (a theme processed once per theme object) would otherwise keep every render's objects.

use super::sealed::Shared;
use std::rc::Rc;

use super::interp::Interp;
use super::value::{Heap, Kind, Scope, Slot, O, V};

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
        let weak: Vec<O> = heap.weak.borrow().iter().filter_map(|w| w.upgrade()).map(O).collect();
        let is_weak = |o: &O| weak.iter().any(|w| w.ptr_eq(o));
        // The weak containers reached so far, and how many of each one's entries have been reached.
        let mut reached_weak: Vec<O> = Vec::new();
        // The sealed objects and scopes passed through, which carry no mark.
        let mut seen: std::collections::HashSet<usize> = std::collections::HashSet::new();
        loop {
            if let Some(v) = values.pop() {
                let V::Obj(o) = v else { continue };
                let guard;
                let d: &super::value::Data = if Shared::is_sealed(&o.0) {
                    // A sealed object is never freed: it is passed through without a write to its memory.
                    if !seen.insert(&*o.0 as *const _ as usize) {
                        continue;
                    }
                    // SAFETY: nothing borrows an object mutably while the collector runs between renders.
                    unsafe { o.0.try_borrow_unguarded() }.expect("an object borrowed during a collection")
                } else {
                    guard = o.0.borrow();
                    if guard.mark.replace(epoch) == epoch {
                        continue;
                    }
                    &guard
                };
                if !weak.is_empty() && matches!(d.kind, Kind::Map(_) | Kind::Set(_)) && is_weak(&o) {
                    for slot in d.props.values() {
                        match slot {
                            Slot::Data(v) => values.push(v.clone()),
                            Slot::Accessor(a) => values.extend(a.0.iter().chain(a.1.iter()).cloned()),
                        }
                    }
                    values.extend(d.proto.iter().map(|p| V::Obj(p.clone())));
                    reached_weak.push(o.clone());
                    continue;
                }
                for slot in d.props.values() {
                    match slot {
                        Slot::Data(v) => push(&mut values, v, epoch),
                        Slot::Accessor(a) => a.0.iter().chain(a.1.iter()).for_each(|v| push(&mut values, v, epoch)),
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
                if Shared::is_sealed(&s) {
                    if !seen.insert(&*s as *const _ as usize) {
                        continue;
                    }
                    // SAFETY: as for a sealed object above.
                    let (slots, extra) = unsafe { (s.slots.try_borrow_unguarded(), s.extra.try_borrow_unguarded()) };
                    slots
                        .expect("a scope borrowed")
                        .iter()
                        .flatten()
                        .for_each(|v| push(&mut values, v, epoch));
                    extra
                        .expect("a scope borrowed")
                        .iter()
                        .for_each(|(_, v)| push(&mut values, v, epoch));
                } else {
                    if s.mark.replace(epoch) == epoch {
                        continue;
                    }
                    s.slots
                        .borrow()
                        .iter()
                        .flatten()
                        .for_each(|v| push(&mut values, v, epoch));
                    s.extra.borrow().iter().for_each(|(_, v)| push(&mut values, v, epoch));
                }
                if let Some(p) = &s.parent {
                    push_scope(&mut scopes, p, epoch);
                }
                continue;
            }
            // An entry whose key is now reached keeps its value; marking that may reach more keys.
            for w in &reached_weak {
                if let Kind::Map(pairs) = &w.0.borrow().kind {
                    for (k, v) in pairs.iter() {
                        // A sealed value carries no mark and is never freed, but what was put in it since it was sealed
                        // is neither: it is passed through once, as a sealed object reached any other way is.
                        let passed = match v {
                            V::Obj(o) if Shared::is_sealed(&o.0) => seen.contains(&(&*o.0 as *const _ as usize)),
                            _ => reached(v, epoch),
                        };
                        if reached(k, epoch) && !passed {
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
                if Shared::is_sealed(&o) {
                    return None;
                }
                let d = o.borrow();
                match &d.kind {
                    Kind::Generator(g) if d.mark.get() != epoch => Some(g.clone()),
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
                if Shared::is_sealed(&o) {
                    continue;
                }
                let mut d = o.borrow_mut();
                if d.mark.get() == epoch {
                    continue;
                }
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
                if Shared::is_sealed(&s) || s.mark.get() == epoch {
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
    pub fn seal(&self) -> usize {
        super::props::seal_shapes();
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
                sealed += 1;
                let d = o.0.borrow();
                for (k, slot) in d.props.iter() {
                    k.seal();
                    match slot {
                        Slot::Data(v) => values.push(v.clone()),
                        Slot::Accessor(a) => values.extend(a.0.iter().chain(a.1.iter()).cloned()),
                    }
                }
                values.extend(d.proto.iter().map(|p| V::Obj(p.clone())));
                match &d.kind {
                    Kind::Array(items) => values.extend(items.iter().cloned()),
                    Kind::Set(items) => values.extend(items.iter().cloned()),
                    Kind::Map(pairs) => pairs.iter().for_each(|(k, v)| values.extend([k.clone(), v.clone()])),
                    Kind::Func(c) => {
                        Shared::seal(c);
                        scopes.push(c.env.clone());
                        values.extend(c.this.iter().cloned());
                        values.extend(c.home.iter().map(|h| V::Obj(h.clone())));
                    }
                    Kind::Class(c) => {
                        Shared::seal(c);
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
        sealed
    }
}

/// Pushes `v` to be marked when it is an object not reached yet.
#[inline]
fn push(values: &mut Vec<V>, v: &V, epoch: u32) {
    if let V::Obj(o) = v {
        push_object(values, o, epoch);
    }
}

#[inline]
fn push_object(values: &mut Vec<V>, o: &O, epoch: u32) {
    if Shared::is_sealed(&o.0) || o.0.borrow().mark.get() != epoch {
        values.push(V::Obj(o.clone()));
    }
}

#[inline]
fn push_scope(scopes: &mut Vec<Shared<Scope>>, s: &Shared<Scope>, epoch: u32) {
    if Shared::is_sealed(s) || s.mark.get() != epoch {
        scopes.push(s.clone());
    }
}

/// Whether a collection has reached `v`: a value that is not an object is never collected.
fn reached(v: &V, epoch: u32) -> bool {
    match v {
        V::Obj(o) => Shared::is_sealed(&o.0) || o.0.borrow().mark.get() == epoch,
        _ => true,
    }
}
