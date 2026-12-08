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

use std::rc::Rc;

use super::interp::Interp;
use super::value::{Heap, Kind, Scope, Slot, O, V};

impl Interp<'_> {
    /// Marks from the world's roots and empties the rest of `heap`. Returns how many objects and scopes were freed.
    pub fn collect(&self, heap: &Heap) -> usize {
        let mut values: Vec<V> = Vec::new();
        let mut scopes: Vec<Rc<Scope>> = vec![self.root.clone()];
        self.roots(&mut values);

        // A new number for this collection: whatever carries it in `mark` has been reached.
        let epoch = heap.epoch.get().wrapping_add(1).max(1);
        heap.epoch.set(epoch);
        let weak: Vec<O> = heap.weak.borrow().iter().filter_map(|w| w.upgrade()).map(O).collect();
        let is_weak = |o: &O| weak.iter().any(|w| w.ptr_eq(o));
        // The weak containers reached so far, and how many of each one's entries have been reached.
        let mut reached_weak: Vec<O> = Vec::new();
        loop {
            if let Some(v) = values.pop() {
                let V::Obj(o) = v else { continue };
                let d = o.0.borrow();
                if d.mark.replace(epoch) == epoch {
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
                        Slot::Data(v) => values.push(v.clone()),
                        Slot::Accessor(g, s) => values.extend(g.iter().chain(s.iter()).cloned()),
                    }
                }
                if let Some(p) = &d.proto {
                    values.push(V::Obj(p.clone()));
                }
                match &d.kind {
                    Kind::Array(items) | Kind::Set(items) => values.extend(items.iter().cloned()),
                    Kind::Map(pairs) => values.extend(pairs.iter().flat_map(|(k, v)| [k.clone(), v.clone()])),
                    Kind::Func(c) => {
                        scopes.push(c.env.clone());
                        values.extend(c.this.iter().cloned());
                        values.extend(c.home.iter().map(|h| V::Obj(h.clone())));
                    }
                    Kind::Class(c) => {
                        scopes.push(c.env.clone());
                        values.extend(c.parent.iter().cloned());
                        values.push(V::Obj(c.prototype.clone()));
                    }
                    Kind::Native(_, Some(v)) => values.push(v.clone()),
                    Kind::Bound(f, this, args) => {
                        values.push(f.clone());
                        values.push(this.clone());
                        values.extend(args.iter().cloned());
                    }
                    Kind::Proxy(t, h) => {
                        values.push(t.clone());
                        values.push(h.clone());
                    }
                    Kind::Promise(state) => state.trace(&mut values),
                    Kind::Regex(_, _, _, last) => values.push(last.clone()),
                    _ => {}
                }
                continue;
            }
            if let Some(s) = scopes.pop() {
                if s.mark.replace(epoch) == epoch {
                    continue;
                }
                values.extend(s.slots.borrow().iter().flatten().cloned());
                values.extend(s.extra.borrow().iter().map(|(_, v)| v.clone()));
                scopes.extend(s.parent.iter().cloned());
                continue;
            }
            // An entry whose key is now reached keeps its value; marking that may reach more keys.
            for w in &reached_weak {
                if let Kind::Map(pairs) = &w.0.borrow().kind {
                    for (k, v) in pairs {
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
            let mut keep = keep.into_iter();
            match &mut w.0.borrow_mut().kind {
                Kind::Map(pairs) => pairs.retain(|_| keep.next().unwrap_or(true)),
                Kind::Set(items) => items.retain(|_| keep.next().unwrap_or(true)),
                _ => {}
            }
        }
        heap.weak.borrow_mut().retain(|w| w.strong_count() > 0);

        // Empty the unreachable, holding what comes out until no borrow is open, then let it all drop.
        let mut garbage = Vec::new();
        let mut freed = 0;
        for w in heap.objects.borrow().iter() {
            let Some(o) = w.upgrade() else { continue };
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
        let mut scope_garbage = Vec::new();
        for w in heap.scopes.borrow().iter() {
            let Some(s) = w.upgrade() else { continue };
            if s.mark.get() == epoch {
                continue;
            }
            scope_garbage.push((
                std::mem::take(&mut *s.slots.borrow_mut()),
                std::mem::take(&mut *s.extra.borrow_mut()),
            ));
            freed += 1;
        }
        drop(garbage);
        drop(scope_garbage);
        heap.objects.borrow_mut().retain(|w| w.strong_count() > 0);
        heap.scopes.borrow_mut().retain(|w| w.strong_count() > 0);
        freed
    }
}

/// Whether a collection has reached `v`: a value that is not an object is never collected.
fn reached(v: &V, epoch: u32) -> bool {
    match v {
        V::Obj(o) => o.0.borrow().mark.get() == epoch,
        _ => true,
    }
}
