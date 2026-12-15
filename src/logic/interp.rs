//! Runs the translated program with JavaScript's rules: scopes and closures, `this` and `super`, classes with
//! fields, getters and static members, exceptions, optional chaining, destructuring and spreading.

use super::props::Hashed;
use super::sealed::Shared;
use crate::logic::jstr::Str;
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use super::ir::{Cls, Func, Lay, Lit, OpCode, Pat, Program, TplPart, E, S};
use super::value::{
    num_to_str, same_value_zero, strict_eq, ClassData, Closure, Data, Kind, PropCache, Scope, Slot, O, V,
};

pub enum Ctl {
    Throw(V),
    Ret(V),
    Brk(Option<String>),
    Cont(Option<String>),
    /// A generator nothing can reach any more is unwinding its stopped body: every frame gives up what it holds
    /// and passes this on. No `catch` takes it and no `finally` runs, as a generator never continued runs neither.
    Abandon,
}
pub type R<T> = Result<T, Ctl>;

thread_local! {
    /// What `typeof` answers, made once: the answer is compared far more often than it changes.
    static TYPE_NAMES: [Str; 8] = ["undefined", "object", "boolean", "number", "string", "function", "symbol", "bigint"].map(Str::from);
}

/// The shared string for a `typeof` answer.
pub(crate) fn type_name(t: &str) -> Str {
    // Told apart by length and first letters, then checked: every answer `typeof` gives is one of these.
    let b = t.as_bytes();
    let i = match (b.len(), b.first(), b.get(1)) {
        (9, _, _) => 0,
        (6, Some(b'o'), _) => 1,
        (7, _, _) => 2,
        (6, Some(b'n'), _) => 3,
        (6, Some(b's'), Some(b't')) => 4,
        (8, _, _) => 5,
        (6, Some(b's'), _) => 6,
        _ => 7,
    };
    TYPE_NAMES.with(|names| {
        let n = &names[i];
        if n.as_str() == t {
            n.clone()
        } else {
            Str::from(t)
        }
    })
}

/// An operator on two numbers, as JavaScript computes it; `None` for one that is not simple arithmetic or comparison.
#[inline]
pub(crate) fn num_binary(op: OpCode, x: f64, y: f64) -> Option<V> {
    Some(match op {
        OpCode::Add => V::Num(x + y),
        OpCode::Sub => V::Num(x - y),
        OpCode::Mul => V::Num(x * y),
        OpCode::Div => V::Num(x / y),
        OpCode::Rem => V::Num(x % y),
        OpCode::Lt => V::Bool(x < y),
        OpCode::Gt => V::Bool(x > y),
        OpCode::Le => V::Bool(x <= y),
        OpCode::Ge => V::Bool(x >= y),
        OpCode::StrictEq | OpCode::Eq => V::Bool(x == y),
        OpCode::StrictNe | OpCode::Ne => V::Bool(x != y),
        OpCode::BitAnd => V::Num((to_i32(x) & to_i32(y)) as f64),
        OpCode::BitOr => V::Num((to_i32(x) | to_i32(y)) as f64),
        OpCode::BitXor => V::Num((to_i32(x) ^ to_i32(y)) as f64),
        OpCode::Shl => V::Num(to_i32(x).wrapping_shl(to_u32(y) & 31) as f64),
        OpCode::Shr => V::Num((to_i32(x) >> (to_u32(y) & 31)) as f64),
        OpCode::UShr => V::Num((to_u32(x) >> (to_u32(y) & 31)) as f64),
        _ => return None,
    })
}

/// How an expression that names something reads in the code (`a.b.c`), for an error that has to say which one.
pub(crate) fn written(e: &E) -> Option<String> {
    match e {
        E::Var { n, .. } => Some(n.to_string()),
        // A module value's id is `<file>#<name>@<n>`: the name is what the code wrote.
        E::Ref { id, .. } => Some(
            id.rsplit_once('#')
                .map_or(&**id, |(_, n)| n.split('@').next().unwrap_or(n))
                .to_string(),
        ),
        E::Global { n } | E::Host { n } | E::React { n } => Some(n.to_string()),
        E::This => Some("this".into()),
        E::Get { o, p, .. } => {
            let base = written(o).unwrap_or_else(|| "(…)".into());
            Some(match &**p {
                E::Lit(Lit::Prim(V::Str(k))) => format!("{base}.{k}"),
                p => format!("{base}[{}]", written(p).unwrap_or_else(|| "…".into())),
            })
        }
        E::Call { f, .. } => Some(format!("{}(…)", written(f)?)),
        _ => None,
    }
}

/// What a function body runs with: its scope, `this`, where `super` looks, and the class being constructed.
/// The variable a derived class's constructor holds its `this` in, as the translator names it.
const DERIVED_THIS: &str = "this%";

#[derive(Clone)]
pub struct Cx {
    pub scope: Shared<Scope>,
    pub this: V,
    pub home: Option<O>,
    pub class: Option<V>,
}

/// What a method call calls: a value, or a built-in method by name.
pub(crate) enum Callee {
    Value(V),
    Native(&'static str),
}

/// A string and its UTF-16 units.
type KeptUnits = (Str, Rc<[u16]>);

/// What a world made a data literal from, held by its cache of what it made: the cache finds the literal by this
/// address, and holding it keeps that address from being taken by another literal while the cache has the entry.
pub(crate) enum Made {
    Text(Rc<str>),
    Data(Rc<serde_json::Value>),
}

impl Made {
    fn key(&self) -> usize {
        match self {
            Made::Text(t) => Rc::as_ptr(t) as *const u8 as usize,
            Made::Data(d) => Rc::as_ptr(d) as usize,
        }
    }
}

/// A value a host stored by name (see `World::keep`).
pub struct Kept {
    pub name: String,
    pub value: V,
    /// The size of the JSON text it was read from.
    pub bytes: usize,
    /// The render that used it last, or that was the latest when it was stored (`Interp::kept_tick`).
    pub used: Cell<u64>,
}

pub struct Interp<'p> {
    pub prog: &'p Program,
    /// Module values, by `Program::global_index`; `None` until first read.
    pub(crate) globals: RefCell<Vec<Option<V>>>,
    busy: RefCell<HashSet<String, foldhash::fast::RandomState>>,
    /// How many modules are running their top level (`boot`, `evaluate_module`).
    booting: Cell<u32>,
    pub(crate) natives: RefCell<HashMap<&'static str, V, foldhash::fast::RandomState>>,
    /// The same built-ins by the address of the name they were asked for with: a built-in is asked for by the
    /// same static name again and again, and an address is found without hashing the text.
    pub(crate) natives_at: RefCell<HashMap<*const u8, V, super::jstr::KeptHash>>,
    pub root: Shared<Scope>,
    /// `process.env` as the host gives it.
    pub env: V,
    /// The clock the host fixes for this render (`Date.now()`, `new Date()`).
    pub now: Cell<f64>,
    /// The state of `Math.random`, xorshift128+ as in V8, seeded at random for each process's interpreter.
    random_state: Cell<[u64; 2]>,
    pub global_this: O,
    pub symbols: RefCell<usize>,
    /// Bytes of strings and array slots this render has built, against [`RENDER_BUDGET`].
    allocated: Cell<usize>,
    /// How deep calls, conversions and rendering are nested, against [`MAX_DEPTH`].
    pub(crate) depth: Cell<usize>,
    /// Objects `JSON.stringify` is inside of, to refuse a cycle as JavaScript does.
    pub visiting: RefCell<Vec<O>>,
    pub jobs: super::promise::Jobs,
    pub(crate) namespaces: RefCell<HashMap<String, V, foldhash::fast::RandomState>>,
    evaluated: RefCell<HashSet<String, foldhash::fast::RandomState>>,
    /// Where the native stack stood when this render began, to measure how much of it the render uses.
    pub(crate) stack_base: Cell<usize>,
    /// The generators whose bodies are running, innermost last: a `yield` stops the last one.
    /// `None` marks an `async` function called from one, whose `await`s are its own.
    pub(crate) running: RefCell<Vec<Option<Rc<super::generator::Gen>>>>,
    /// What the running generator's body holds that no scope does (see `generator::Held`): swapped into and out
    /// of the generator as it starts and stops, so the collector reaches it while the body is stopped.
    pub(crate) held: super::generator::Held,
    pub react: super::render::ReactState,
    /// Object and array literals, made once per world as a module would hold them (see `E::Lit`).
    pub(crate) lits: RefCell<HashMap<usize, (V, Made), foldhash::fast::RandomState>>,
    /// The UTF-16 units of the strings last read by index, so a loop over a long string
    /// (`charCodeAt(i)`, `slice`, `length`) does not convert the whole string at every step.
    units: RefCell<Vec<KeptUnits>>,
    /// Where in the long strings searched last the positions asked for are.
    pub(super) places: RefCell<super::places::Places>,
    /// Values a host stored by name to pass to later renders without sending them again (see `World::keep`).
    pub kept: RefCell<Vec<Kept>>,
    /// The most bytes of JSON text kept at once (see `World::limit_kept`).
    pub kept_limit: Cell<usize>,
    /// Counts renders: a kept value is marked with the count of the last one that used it.
    pub kept_tick: Cell<u64>,
    /// The names the latest render that named kept values asked for, found or not.
    pub kept_named: RefCell<Vec<String>>,
    /// Whether the program has changed a built-in prototype (see `intrinsics`).
    pub(crate) patched: Cell<bool>,
    /// How many times a built-in prototype has been changed.
    pub(crate) proto_epoch: Cell<u64>,
    /// The `proto_epoch` at which `RegExp.prototype` was last found to be the built-in one.
    pub(crate) regexp_checked: Cell<u64>,
    /// This interpreter's number, which its generators carry (see `generator::open_world`).
    pub(crate) world: usize,
    /// The iterators open on maps and sets (see `collection`).
    pub(crate) cursors: super::collection::Cursors,
}

impl Drop for Interp<'_> {
    fn drop(&mut self) {
        self.close_world();
    }
}

impl<'p> Interp<'p> {
    /// Parses data the program carries as JSON text.
    fn data(&self, text: &str) -> R<serde_json::Value> {
        serde_json::from_str(text)
            .map_err(|e| Ctl::Throw(self.error("SyntaxError", &format!("data in the program: {e}"))))
    }

    /// Gives `process.env` the values of `env` in place of those it has: the same object, so what holds it sees them.
    pub fn replace_env(&self, env: &serde_json::Value) {
        if let V::Obj(o) = &self.env {
            o.0.borrow_mut().props = Default::default();
        }
        if let Some(values) = env.as_object() {
            for (k, v) in values {
                let _ = self.set(&self.env, k, V::from_json(v));
            }
        }
    }

    pub fn new(prog: &'p Program, env: V, now: f64) -> Self {
        Interp {
            prog,
            globals: RefCell::new(vec![None; prog.global_count()]),
            busy: RefCell::new(HashSet::default()),
            booting: Cell::new(0),
            natives: RefCell::new(HashMap::default()),
            natives_at: RefCell::new(HashMap::default()),
            root: Scope::root(),
            env,
            now: Cell::new(now),
            random_state: Cell::new(random_seed()),
            global_this: O::new(Kind::Plain, None),
            symbols: RefCell::new(0),
            allocated: Cell::new(0),
            depth: Cell::new(0),
            visiting: RefCell::new(Vec::new()),
            jobs: Default::default(),
            namespaces: RefCell::new(HashMap::default()),
            evaluated: RefCell::new(HashSet::default()),
            stack_base: Cell::new(0),
            running: RefCell::new(Vec::new()),
            held: Default::default(),
            react: Default::default(),
            lits: RefCell::new(HashMap::default()),
            units: RefCell::new(Vec::new()),
            places: RefCell::default(),
            kept: RefCell::new(Vec::new()),
            kept_limit: Cell::new(usize::MAX),
            kept_tick: Cell::new(0),
            kept_named: RefCell::new(Vec::new()),
            patched: Cell::new(false),
            proto_epoch: Cell::new(0),
            regexp_checked: Cell::new(0),
            world: super::generator::open_world(),
            cursors: Default::default(),
        }
    }

    /// Everything a world holds between renders: what the collector must keep.
    pub fn roots(&self, out: &mut Vec<V>) {
        out.extend(self.globals.borrow().iter().flatten().cloned());
        out.extend(self.natives.borrow().values().cloned());
        out.extend(self.namespaces.borrow().values().cloned());
        out.extend(self.lits.borrow().values().map(|(v, _)| v.clone()));
        out.extend(self.visiting.borrow().iter().map(|o| V::Obj(o.clone())));
        out.push(self.env.clone());
        out.push(V::Obj(self.global_this.clone()));
        out.extend(self.kept.borrow().iter().map(|k| k.value.clone()));
        self.jobs.trace(out);
        self.react.trace(out);
    }

    /// Clears what a render may leave half done when it fails: queued jobs, open providers, an interrupted
    /// module evaluation (which runs again next time, as a failed dynamic import does).
    pub fn end_render(&self) {
        self.jobs.0.borrow_mut().clear();
        self.jobs.1.borrow_mut().clear();
        self.jobs.3.set(0.0);
        self.visiting.borrow_mut().clear();
        self.busy.borrow_mut().clear();
        self.react.reset();
    }

    /// Readies a long-lived world for its next render: the clock, and the per-render limits.
    pub fn begin_render(&self, now: f64) {
        self.now.set(now);
        self.allocated.set(0);
        self.depth.set(0);
        self.stack_base.set(0);
    }

    /// Counts memory a render builds from data (strings, array slots) and stops the render past the budget,
    /// so a page cannot make the server allocate without bound.
    pub fn charge(&self, bytes: usize) -> R<()> {
        let total = self.allocated.get().saturating_add(bytes);
        self.allocated.set(total);
        if total > RENDER_BUDGET {
            return self.unsupported(format!(
                "a render that builds more than {} MB of strings and arrays",
                RENDER_BUDGET >> 20
            ));
        }
        Ok(())
    }

    /// One level deeper; past [`MAX_DEPTH`] this throws what JavaScript throws, before the native stack runs out.
    pub fn enter(&self) -> R<Depth<'_>> {
        let d = self.depth.get() + 1;
        let here = std::hint::black_box(&d) as *const usize as usize;
        if self.stack_base.get() == 0 {
            self.stack_base.set(here);
        }
        if d > MAX_DEPTH || self.stack_base.get().abs_diff(here) > STACK_BUDGET {
            return Err(Ctl::Throw(self.error("RangeError", "Maximum call stack size exceeded")));
        }
        self.depth.set(d);
        Ok(Depth(&self.depth))
    }

    /// One string may not pass [`MAX_RENDER_STRING`] bytes: past it the render stops.
    pub fn string_size(&self, bytes: usize) -> R<()> {
        if bytes > MAX_RENDER_STRING {
            return self.unsupported(format!("a string longer than {} MB", MAX_RENDER_STRING >> 20));
        }
        Ok(())
    }

    // ---- errors ----------------------------------------------------------------------------------------------
    pub fn error(&self, name: &str, message: &str) -> V {
        let o = O::new(Kind::Error, self.error_prototype(name));
        o.set_own("name", V::str(name));
        o.set_own("message", V::str(message));
        o.set_own("stack", V::str(&format!("{name}: {message}")));
        // As in JavaScript, none of these shows in `JSON.stringify(error)` or `Object.keys(error)`.
        for key in ["name", "message", "stack"] {
            o.hide(key);
        }
        V::Obj(o)
    }
    pub fn type_error<T>(&self, message: impl AsRef<str>) -> R<T> {
        Err(Ctl::Throw(self.error("TypeError", message.as_ref())))
    }
    pub fn unsupported<T>(&self, what: impl AsRef<str>) -> R<T> {
        Err(Ctl::Throw(self.error("LyiteUnsupported", what.as_ref())))
    }

    /// Draws `Math.random` from a new state: a world made in one process and served in another (`fork`) must not repeat
    /// the numbers of every other process made from it.
    pub fn reseed_random(&self) {
        self.random_state.set(system_seed());
    }

    /// `Math.random()`: the next number of the generator, in [0, 1) with 52 random bits, as V8 makes it.
    pub fn random(&self) -> f64 {
        let [mut s1, s0] = self.random_state.get();
        s1 ^= s1 << 23;
        s1 ^= s1 >> 17;
        s1 ^= s0;
        s1 ^= s0 >> 26;
        self.random_state.set([s0, s1]);
        f64::from_bits((s0 >> 12) | 0x3FF0_0000_0000_0000) - 1.0
    }

    // ---- module values ---------------------------------------------------------------------------------------
    pub fn global(&self, id: &str) -> R<V> {
        let slot = self.prog.global_place(id);
        if let Some(v) = slot.and_then(|i| self.globals.borrow()[i].clone()) {
            return Ok(v);
        }
        if !self.busy.borrow_mut().insert(id.to_string()) {
            let hoisted = self.prog.global(id).and_then(Result::ok).is_some_and(|g| g.is_var);
            if hoisted {
                return Ok(V::Undef);
            }
            return Err(Ctl::Throw(
                self.error("ReferenceError", &format!("{id} is used before it is initialised")),
            ));
        }
        let def = self
            .prog
            .global(id)
            .ok_or_else(|| Ctl::Throw(self.error("ReferenceError", &format!("{id} is not in the program"))))?
            .map_err(|message| Ctl::Throw(self.error("Error", &message)))?;
        let cx = Cx {
            scope: self.root.clone(),
            this: V::Undef,
            home: None,
            class: None,
        };
        let value = if let Some(f) = &def.func {
            self.closure(f, &cx)
        } else if let Some(c) = &def.cls {
            let name = id.split('#').nth(1).and_then(|s| s.split('@').next()).unwrap_or("");
            // A class can refer to itself in its own static fields: it is registered before they run.
            self.class(c, &cx, name, Some(id))?
        } else if def.ran.get() || def.init.borrow().is_some() {
            // Run once per world, then let go; a later world of the program reads it again.
            let init = def.init.borrow_mut().take();
            def.ran.set(true);
            let init = match init {
                Some(init) => init,
                None => match self.prog.initialiser(id) {
                    Ok(Some(init)) => init,
                    Ok(None) => E::Undef,
                    Err(message) => return Err(Ctl::Throw(self.error("Error", &message))),
                },
            };
            let value = self.eval(&init, &cx);
            drop(init);
            value?
        } else {
            V::Undef
        };
        if let Some(i) = slot {
            self.globals.borrow_mut()[i] = Some(value.clone());
        }
        self.busy.borrow_mut().remove(id);
        Ok(value)
    }

    fn set_global(&self, id: &str, value: V) {
        if let Some(i) = self.prog.global_place(id) {
            self.globals.borrow_mut()[i] = Some(value);
        }
    }

    pub fn native(&self, name: &'static str) -> V {
        if let Some(v) = self.natives_at.borrow().get(&name.as_ptr()) {
            return v.clone();
        }
        if let Some(v) = self.natives.borrow().get(name) {
            let v = v.clone();
            self.natives_at.borrow_mut().insert(name.as_ptr(), v.clone());
            return v;
        }
        let kind = if super::intrinsics::is_builtin_object(name) {
            Kind::Builtin(name)
        } else {
            Kind::Native(name, None)
        };
        let o = O::new(kind, None);
        let v = V::Obj(o.clone());
        self.natives.borrow_mut().insert(name, v.clone());
        // Its own properties, which may name built-ins that name it in turn: it is found by then.
        self.realize(name, &o);
        v
    }

    pub fn closure(&self, func: &Shared<Func>, cx: &Cx) -> V {
        let this = if func.arrow { Some(cx.this.clone()) } else { None };
        Scope::capture(&cx.scope);
        self.func_object(Closure {
            func: func.clone(),
            env: cx.scope.clone(),
            this,
            home: if func.arrow { cx.home.clone() } else { None },
        })
    }

    // ---- classes ---------------------------------------------------------------------------------------------
    pub fn class(&self, c: &Rc<Cls>, cx: &Cx, name: &str, register: Option<&str>) -> R<V> {
        let parent = match &c.ext {
            Some(e) => Some(self.eval(e, cx)?),
            None => None,
        };
        let parent_proto = match &parent {
            Some(p) => match self.get_str(p, "prototype")? {
                V::Obj(o) => Some(o),
                V::Null => None,
                _ => return self.type_error(format!("class {name} extends a value that is not a class")),
            },
            None => None,
        };
        let prototype = O::new(Kind::Plain, parent_proto);
        Scope::capture(&cx.scope);
        let data = Shared::new(ClassData {
            cls: c.clone(),
            env: cx.scope.clone(),
            parent: parent.clone(),
            prototype: prototype.clone(),
            name: Str::from(name),
            size: Cell::new(0),
        });
        let class_obj = O::new(Kind::Class(data), parent.as_ref().and_then(|p| p.obj().cloned()));
        let class_v = V::Obj(class_obj.clone());
        prototype.set_own("constructor", class_v.clone());
        for (m, f) in &c.methods {
            let clo = Closure {
                func: f.clone(),
                env: cx.scope.clone(),
                this: None,
                home: Some(prototype.clone()),
            };
            let method = self.func_object(clo);
            prototype
                .0
                .borrow_mut()
                .props
                .insert(super::props::intern(m), Slot::Data(method));
        }
        for (g, f) in &c.getters {
            let clo = Closure {
                func: f.clone(),
                env: cx.scope.clone(),
                this: None,
                home: Some(prototype.clone()),
            };
            prototype.0.borrow_mut().props.insert(
                super::props::intern(g),
                Slot::accessor(Some(V::Obj(O::new(Kind::Func(Shared::new(clo)), None))), None),
            );
        }
        for (m, f) in &c.statics {
            let clo = Closure {
                func: f.clone(),
                env: cx.scope.clone(),
                this: None,
                home: Some(class_obj.clone()),
            };
            class_obj.set_own(m, self.func_object(clo));
        }
        for (g, f) in &c.static_getters {
            let clo = Closure {
                func: f.clone(),
                env: cx.scope.clone(),
                this: None,
                home: Some(class_obj.clone()),
            };
            class_obj.0.borrow_mut().props.insert(
                super::props::intern(g),
                Slot::accessor(Some(V::Obj(O::new(Kind::Func(Shared::new(clo)), None))), None),
            );
        }
        // A setter joins the getter of the same name, if there is one.
        for (setters, home) in [(&c.setters, &prototype), (&c.static_setters, &class_obj)] {
            for (n, f) in setters {
                let clo = Closure {
                    func: f.clone(),
                    env: cx.scope.clone(),
                    this: None,
                    home: Some(home.clone()),
                };
                let set = V::Obj(O::new(Kind::Func(Shared::new(clo)), None));
                let get = match home.own(n) {
                    Some(Slot::Accessor(a)) => a.0,
                    _ => None,
                };
                home.0
                    .borrow_mut()
                    .props
                    .insert(super::props::intern(n), Slot::accessor(get, Some(set)));
            }
        }
        // Members with a computed name, their keys evaluated in source order.
        for m in c.computed.iter() {
            let key = self.eval(&m.key, cx)?;
            let key = self.key(&key)?;
            let home = if m.is_static { &class_obj } else { &prototype };
            let clo = Closure {
                func: m.f.clone(),
                env: cx.scope.clone(),
                this: None,
                home: Some(home.clone()),
            };
            let slot = match &*m.kind {
                "m" => Slot::Data(self.func_object(clo)),
                kind => {
                    let f = V::Obj(O::new(Kind::Func(Shared::new(clo)), None));
                    let (get, set) = match home.own(&key) {
                        Some(Slot::Accessor(a)) => *a,
                        _ => (None, None),
                    };
                    if kind == "g" {
                        Slot::accessor(Some(f), set)
                    } else {
                        Slot::accessor(get, Some(f))
                    }
                }
            };
            home.0.borrow_mut().props.insert(super::props::intern(&key), slot);
        }
        // Class members are not enumerable: `for…in` over an instance does not list its methods.
        for o in [&prototype, &class_obj] {
            let keys = o.all_keys();
            let mut d = o.0.borrow_mut();
            for k in keys {
                d.set_hidden(&k, true);
            }
        }
        if let Some(id) = register {
            self.set_global(id, class_v.clone());
        }
        // A class expression's own name is bound before its static parts run, which may already use it.
        if let Some(n) = &c.self_name {
            cx.scope.declare(n, class_v.clone());
        }
        let scx = Cx {
            scope: cx.scope.clone(),
            this: class_v.clone(),
            home: Some(class_obj.clone()),
            class: None,
        };
        for f in &c.static_fields {
            if let Some(block) = &f.block {
                let bcx = self.scoped(&scx, &f.layout);
                self.exec_body(block, bcx.as_ref().unwrap_or(&scx))?;
                continue;
            }
            let v = match &f.v {
                Some(e) => self.eval(e, &scx)?,
                None if c.assign => continue,
                None => V::Undef,
            };
            if c.assign {
                self.set(&class_v, &f.n, v)?;
            } else {
                class_obj.set_own(&f.n, v);
            }
        }
        if c.member_decorators.is_empty() && c.decorators.is_empty() {
            return Ok(class_v);
        }
        // `__decorate` as TypeScript emits it for `experimentalDecorators`.
        let describe = self.native("Object.getOwnPropertyDescriptor");
        let define = self.native("Object.defineProperty");
        for m in &c.member_decorators {
            let target = if m.is_static {
                class_v.clone()
            } else {
                V::Obj(prototype.clone())
            };
            let key = V::str(&m.n);
            let mut desc = if m.desc {
                self.call(&describe, V::Undef, vec![target.clone(), key.clone()])?
            } else {
                V::Undef
            };
            let ds = m.ds.iter().map(|d| self.eval(d, cx)).collect::<R<Vec<_>>>()?;
            for d in ds.iter().rev() {
                let r = self.call(d, V::Undef, vec![target.clone(), key.clone(), desc.clone()])?;
                if r.truthy() {
                    desc = r;
                }
            }
            if desc.truthy() {
                self.call(&define, V::Undef, vec![target, key, desc])?;
            }
        }
        let mut result = class_v;
        let ds = c.decorators.iter().map(|d| self.eval(d, cx)).collect::<R<Vec<_>>>()?;
        for d in ds.iter().rev() {
            let r = self.call(d, V::Undef, vec![result.clone()])?;
            if r.truthy() {
                result = r;
            }
        }
        if let Some(id) = register {
            self.set_global(id, result.clone());
        }
        Ok(result)
    }

    pub fn construct(&self, f: &V, args: Vec<V>) -> R<V> {
        let Some(o) = f.obj() else {
            return self.type_error("not a constructor");
        };
        let class = match &o.0.borrow().kind {
            Kind::Class(c) => Some(c.clone()),
            _ => None,
        };
        if let Some(class) = class {
            // A class's `prototype` is the one it was made with (`get_from` answers it the same way).
            let props = super::props::Props::with_capacity(class.size.get() as usize);
            let inst = O::plain(props, Some(class.prototype.clone()));
            let inst = V::Obj(inst);
            return match self.init_instance(f, &inst, args)? {
                Some(other) => Ok(other),
                None => {
                    if let V::Obj(i) = &inst {
                        class.size.set(i.0.borrow().props.len() as u32);
                    }
                    Ok(inst)
                }
            };
        }
        let native = match &o.0.borrow().kind {
            Kind::Native(n, _) => Some(*n),
            Kind::Func(c) if c.func.gen || c.func.arrow || c.func.method => {
                return self.type_error("not a constructor")
            }
            Kind::Func(_) => None,
            // `new` of a bound function constructs the function it calls, with the bound arguments first.
            Kind::Bound(b) => {
                let (t, mut all) = (b.0.clone(), b.2.clone());
                all.extend(args);
                return self.construct(&t, all);
            }
            _ => return self.type_error("not a constructor"),
        };
        match native {
            Some(n) => self.construct_native(n, args, None),
            None => {
                // A plain function used with `new`.
                let inst = V::Obj(O::new(Kind::Plain, self.get_str(f, "prototype")?.obj().cloned()));
                let r = self.call(f, inst.clone(), args)?;
                Ok(if matches!(r, V::Obj(_)) { r } else { inst })
            }
        }
    }

    /// Runs a class's constructor chain on an instance that already exists. A constructor may return another
    /// object, which then replaces the instance.
    fn init_instance(&self, class: &V, inst: &V, args: Vec<V>) -> R<Option<V>> {
        let data = match &class.obj().unwrap().0.borrow().kind {
            Kind::Class(d) => Some(d.clone()),
            Kind::Native(n, _) => {
                let n = *n;
                self.init_native_instance(n, inst, &args)?;
                return Ok(None);
            }
            Kind::Func(_) | Kind::Bound(..) => None,
            _ => return Ok(None),
        };
        // A class may extend a plain function: it runs on the instance, and an object it returns replaces it.
        let Some(data) = data else {
            let r = self.call(class, inst.clone(), args)?;
            return Ok(if matches!(r, V::Obj(_)) { Some(r) } else { None });
        };
        match &data.cls.ctor {
            Some(ctor) => {
                let scope = self.fn_scope(ctor, &data.env);
                let cx = Cx {
                    scope,
                    this: inst.clone(),
                    home: Some(data.prototype.clone()),
                    class: Some(class.clone()),
                };
                if data.parent.is_none() {
                    self.init_fields(&data, inst)?;
                }
                // A constructor has its `arguments` like any function: `super(...arguments)` passes them on.
                if ctor.args {
                    let list = V::Obj(O::new(Kind::Array(args.clone()), None));
                    cx.scope.declare(&Str::from("arguments"), list);
                }
                self.bind_params(ctor.params(), args, &cx)?;
                let body = super::compile::Body::of_func(ctor);
                let replaced = || match cx.scope.lookup(DERIVED_THIS) {
                    Some(V::Obj(o)) if !matches!(inst, V::Obj(i) if i.ptr_eq(&o)) => Some(V::Obj(o)),
                    _ => None,
                };
                match body.run(self, &cx) {
                    Ok(()) => Ok(replaced()),
                    Err(Ctl::Ret(v)) => Ok(if matches!(v, V::Obj(_)) { Some(v) } else { replaced() }),
                    Err(e) => Err(e),
                }
            }
            None => {
                if let Some(parent) = &data.parent {
                    if let Some(other) = self.init_instance(parent, inst, args)? {
                        self.init_fields(&data, &other)?;
                        return Ok(Some(other));
                    }
                }
                self.init_fields(&data, inst)?;
                Ok(None)
            }
        }
    }

    fn init_fields(&self, data: &ClassData, inst: &V) -> R<()> {
        if data.cls.fields.is_empty() {
            return Ok(());
        }
        // Field initialisers declare nothing, so they run in the scope the class was made in.
        let cx = Cx {
            scope: data.env.clone(),
            this: inst.clone(),
            home: Some(data.prototype.clone()),
            class: None,
        };
        for f in &data.cls.fields {
            let v = match &f.v {
                Some(e) => self.eval(e, &cx)?,
                None if data.cls.assign => continue,
                None => V::Undef,
            };
            if data.cls.assign {
                self.set(inst, &f.n, v)?;
            } else {
                self.define(inst, &f.n, v);
            }
        }
        Ok(())
    }

    /// The ReferenceError of a name that cannot be read or assigned: not declared, or declared further on and not
    /// yet initialised.
    #[cold]
    pub(crate) fn name_error(&self, scope: &Scope, n: &str) -> Ctl {
        let message = if scope.uninitialised(n) {
            format!("Cannot access '{n}' before initialization")
        } else {
            format!("{n} is not defined")
        };
        Ctl::Throw(self.error("ReferenceError", &message))
    }

    pub fn define(&self, target: &V, key: &str, v: V) {
        if let V::Obj(o) = target {
            o.set_own(key, v);
        }
    }

    // ---- functions -------------------------------------------------------------------------------------------
    pub fn call(&self, f: &V, this: V, args: Vec<V>) -> R<V> {
        let Some(o) = f.obj() else {
            return self.type_error(format!("{} is not a function", self.describe(f)));
        };
        let d = o.0.borrow();
        match &d.kind {
            Kind::Func(c) => {
                let c = c.clone();
                drop(d);
                self.run_closure(f, &c, this, args)
            }
            Kind::Native(n, bound) => {
                let (n, this) = (*n, bound.clone().unwrap_or(this));
                drop(d);
                self.call_native(n, this, &args)
            }
            Kind::Bound(b) => {
                let (target, bthis, mut all) = (**b).clone();
                drop(d);
                all.extend(args);
                self.call(&target, bthis, all)
            }
            Kind::Class(_) => {
                drop(d);
                self.type_error("Class constructor cannot be invoked without 'new'")
            }
            Kind::Proxy(p) => {
                let t = p.0.clone();
                drop(d);
                self.call(&t, this, args)
            }
            Kind::Builtin("Function.prototype") => Ok(V::Undef),
            _ => {
                drop(d);
                self.type_error(format!("{} is not a function", self.describe(f)))
            }
        }
    }

    /// A call of `f`, whose closure is `clo`.
    pub fn run_closure(&self, f: &V, clo: &Closure, this: V, args: Vec<V>) -> R<V> {
        if super::vm::runs(&clo.func) {
            let mut args = args;
            return super::vm::invoke(self, clo, this, &mut args);
        }
        let body = super::compile::Body::of_func(&clo.func);
        if let Some(params) = body.plain_params() {
            let scope = body.scope(self, &clo.func, &clo.env);
            if !params.is_empty() {
                params.write(&mut scope.slots.borrow_mut(), args.into_iter());
            }
            return self.run_body(clo, body, this, scope);
        }
        if clo.func.gen {
            return self.call_generator(f, clo, this, args);
        }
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
        if clo.func.is_async {
            // Inside a generator's body, the `await`s of an `async` function it calls are the function's own.
            let inside = !self.running.borrow().is_empty();
            let held = if inside {
                self.running.borrow_mut().push(None);
                Some(self.held.pause())
            } else {
                None
            };
            let result = body.call(self, &cx);
            if let Some(held) = held {
                self.held.unpause(held);
                self.running.borrow_mut().pop();
            }
            return self.async_result(result);
        }
        body.call(self, &cx)
    }

    /// A call whose arguments the caller already wrote into `scope` (see `compile::call`).
    pub(crate) fn run_body(&self, clo: &Closure, body: &super::compile::Body, this: V, scope: Shared<Scope>) -> R<V> {
        let _depth = self.enter()?;
        let cx = Cx {
            scope,
            this: match &clo.this {
                Some(t) => t.clone(),
                None => this,
            },
            home: clo.home.clone(),
            class: None,
        };
        let result = match body.plain_params() {
            Some(params) => params.fill_defaults(self, &cx).and_then(|()| body.call(self, &cx)),
            None => body.call(self, &cx),
        };
        body.release_call(cx.scope, &clo.func);
        result
    }

    /// The scope a call of `func` runs in: a new one when it declares names, its closure's own when it declares none.
    pub(crate) fn fn_scope(&self, func: &Func, env: &Shared<Scope>) -> Shared<Scope> {
        match func.layout().get() {
            Some(l) if l.names.is_empty() => env.clone(),
            Some(l) => Scope::with_layout(env, l),
            None => Scope::child(env),
        }
    }

    pub(crate) fn bind_params(&self, params: &[super::ir::Param], args: Vec<V>, cx: &Cx) -> R<()> {
        let mut args = args.into_iter();
        for p in params {
            if p.rest {
                let rest: Vec<V> = args.by_ref().collect();
                self.bind(&p.pat, V::Obj(O::new(Kind::Array(rest), None)), cx, true)?;
                break;
            }
            let mut v = args.next().unwrap_or(V::Undef);
            if matches!(v, V::Undef) {
                if let Some(d) = &p.def {
                    v = self.eval(d, cx)?;
                }
            }
            // A plain name the loader placed in this very scope: its slot, as `bind` would write it.
            if let Pat::Id { r, .. } = &p.pat {
                if let Some(r) = r.get() {
                    if r.hops == 0 && crate::logic::sealed::Shared::ptr_eq(&cx.scope.layout, &r.layout) {
                        cx.scope.slots.borrow_mut()[r.slot as usize] = Some(v);
                        continue;
                    }
                }
            }
            self.bind(&p.pat, v, cx, true)?;
        }
        Ok(())
    }

    /// Destructuring: declares (or assigns) every name a pattern binds.
    pub fn bind(&self, pat: &Pat, v: V, cx: &Cx, declare: bool) -> R<()> {
        match pat {
            Pat::Target { t } => self.assign_to(t, v, cx)?,
            Pat::Id { n, r } => {
                if declare {
                    // The loader found the slot in this very scope: write it without searching the names.
                    match r.get() {
                        Some(r) if r.hops == 0 && crate::logic::sealed::Shared::ptr_eq(&cx.scope.layout, &r.layout) => {
                            cx.scope.slots.borrow_mut()[r.slot as usize] = Some(v);
                        }
                        _ => cx.scope.declare(n, v),
                    }
                } else if !match r.get() {
                    Some(r) => cx.scope.set_resolved(r, n, v),
                    None => cx.scope.assign(n, v),
                } {
                    return Err(self.name_error(&cx.scope, n));
                }
            }
            Pat::Obj { props, rest, rp } => {
                if v.is_nullish() {
                    return self.type_error("Cannot destructure undefined or null");
                }
                let _held = self.held.hold(&v);
                let mut taken: Vec<Str> = Vec::with_capacity(props.len());
                for p in props {
                    let key = match &p.computed {
                        Some(k) => {
                            let k = self.eval(k, cx)?;
                            self.key(&k)?
                        }
                        None => p.key.clone(),
                    };
                    // A plain object's own or inherited data property is read in place.
                    let plain = match &v {
                        V::Obj(o) => o.plain_get(&key),
                        _ => None,
                    };
                    let mut item = match plain {
                        Some(item) => item,
                        None => self.get_str(&v, &key)?,
                    };
                    taken.push(key);
                    if matches!(item, V::Undef) {
                        if let Some(d) = &p.def {
                            item = self.eval(d, cx)?;
                        }
                    }
                    self.bind(&p.pat, item, cx, declare)?;
                }
                if rest.is_some() || rp.is_some() {
                    let out = O::new(Kind::Plain, None);
                    if let V::Obj(o) = &v {
                        for k in o.keys() {
                            if !taken.contains(&k) {
                                let item = match o.plain_get(&k) {
                                    Some(item) => item,
                                    None => self.get_str(&v, &k)?,
                                };
                                out.set_own_rc(&k, item);
                            }
                        }
                    }
                    self.bind_rest(rest, rp, V::Obj(out), cx, declare)?;
                }
            }
            Pat::Arr { items, rest, rp } => {
                // A short array, as `[key, value]` of `Object.entries`, is read in place.
                if rest.is_none() && rp.is_none() {
                    let direct = match &v {
                        V::Obj(o) => o.0.borrow().plain_items().map(|list| {
                            (0..items.len())
                                .map(|i| list.get(i).cloned().unwrap_or(V::Undef))
                                .collect::<Vec<V>>()
                        }),
                        _ => None,
                    };
                    if let Some(values) = direct {
                        for (item, mut x) in items.iter().zip(values) {
                            if let Some(item) = item {
                                if matches!(x, V::Undef) {
                                    if let Some(d) = &item.def {
                                        x = self.eval(d, cx)?;
                                    }
                                }
                                self.bind(&item.pat, x, cx, declare)?;
                            }
                        }
                        return Ok(());
                    }
                }
                let has_rest = rest.is_some() || rp.is_some();
                self.destructure(
                    &v,
                    items.len(),
                    has_rest,
                    |i, fetch| match &items[i] {
                        Some(item) => {
                            // A place (`o[k]`) is worked out before the value is read, as JavaScript does.
                            let place = self.target_place(&item.pat, cx)?;
                            let mut x = fetch()?;
                            if matches!(x, V::Undef) {
                                if let Some(d) = &item.def {
                                    x = self.eval(d, cx)?;
                                }
                            }
                            match place {
                                Some((o, k)) => self.set_rc(&o, &k, x),
                                None => self.bind(&item.pat, x, cx, declare),
                            }
                        }
                        None => fetch().map(drop),
                    },
                    |collect| match (rp, rest) {
                        (Some(p), _) => {
                            let place = self.target_place(p, cx)?;
                            let list = V::Obj(O::new(Kind::Array(collect()?), None));
                            match place {
                                Some((o, k)) => self.set_rc(&o, &k, list),
                                None => self.bind(p, list, cx, declare),
                            }
                        }
                        (None, Some(r)) => self.bind(
                            &Pat::Id {
                                n: r.clone(),
                                r: Default::default(),
                            },
                            V::Obj(O::new(Kind::Array(collect()?), None)),
                            cx,
                            declare,
                        ),
                        (None, None) => Ok(()),
                    },
                )?;
            }
        }
        Ok(())
    }

    /// Binds what a pattern's `...rest` collected: to its name, or to the pattern or place it is.
    fn bind_rest(&self, name: &Option<Str>, pat: &Option<Box<Pat>>, v: V, cx: &Cx, declare: bool) -> R<()> {
        match (name, pat) {
            (Some(n), _) => self.bind(
                &Pat::Id {
                    n: n.clone(),
                    r: Default::default(),
                },
                v,
                cx,
                declare,
            ),
            (None, Some(p)) => self.bind(p, v, cx, declare),
            (None, None) => Ok(()),
        }
    }

    // ---- statements ------------------------------------------------------------------------------------------
    pub fn exec_body(&self, body: &[S], cx: &Cx) -> R<()> {
        // Function declarations are usable before the line they are written on.
        for s in body {
            if let S::Let {
                pat: Pat::Id { n, .. },
                v: E::Fn { func },
            } = s
            {
                if !func.arrow {
                    cx.scope.declare(n, self.closure(func, cx));
                }
            }
        }
        for s in body {
            self.exec(s, cx)?;
        }
        Ok(())
    }

    /// The context a block runs in: a new scope when it declares names, the enclosing one when it declares none.
    /// A block the loader did not lay out gets a scope that keeps its names by name.
    pub(crate) fn scoped(&self, cx: &Cx, lay: &Lay) -> Option<Cx> {
        match lay.get() {
            Some(l) if l.names.is_empty() => None,
            Some(l) => Some(Cx {
                scope: Scope::with_layout(&cx.scope, l),
                ..cx.clone()
            }),
            None => Some(Cx {
                scope: Scope::child(&cx.scope),
                ..cx.clone()
            }),
        }
    }

    fn block(&self, body: &[S], lay: &Lay, cx: &Cx) -> R<()> {
        let inner = self.scoped(cx, lay);
        self.exec_body(body, inner.as_ref().unwrap_or(cx))
    }

    pub(crate) fn exec(&self, s: &S, cx: &Cx) -> R<()> {
        self.exec_at(s, cx, None)
    }

    /// A statement, for a loop the one a labelled `continue` names.
    fn exec_at(&self, s: &S, cx: &Cx, label: Option<&str>) -> R<()> {
        use super::compile::continues;
        match s {
            S::Let { pat, v } => {
                if let (Pat::Id { .. }, E::Fn { func }) = (pat, v) {
                    if !func.arrow {
                        return Ok(());
                    }
                }
                let value = self.eval(v, cx)?;
                self.bind(pat, value, cx, true)
            }
            S::Ret { v } => Err(Ctl::Ret(self.eval(v, cx)?)),
            S::Expr { v } => self.eval(v, cx).map(|_| ()),
            S::If { c, t, e, lt, le } => {
                if self.eval(c, cx)?.truthy() {
                    self.block(t, lt, cx)
                } else {
                    self.block(e, le, cx)
                }
            }
            S::Block { body, l } => self.block(body, l, cx),
            S::ForOf { pat, of, body, l, aw } => {
                let of = self.eval(of, cx)?;
                self.for_of(&of, *aw, label, &cx.scope, |item| {
                    let inner = self.scoped(cx, l);
                    let inner = inner.as_ref().unwrap_or(cx);
                    self.bind(pat, item, inner, true)?;
                    self.exec_body(body, inner)
                })
            }
            S::ForIn { pat, of, body, l } => {
                let target = self.eval(of, cx)?;
                let _held = self.held.hold(&target);
                for k in self.for_in_keys(&target)? {
                    if !self.for_in_has(&target, &k) {
                        continue;
                    }
                    let inner = self.scoped(cx, l);
                    let inner = inner.as_ref().unwrap_or(cx);
                    self.bind(pat, V::Str(k), inner, true)?;
                    match self.exec_body(body, inner) {
                        Err(Ctl::Brk(None)) => break,
                        Err(Ctl::Cont(l)) if continues(&l, label) => continue,
                        other => other?,
                    }
                }
                Ok(())
            }
            S::For {
                init,
                c,
                step,
                body,
                lo,
                lb,
            } => {
                let outer = self.scoped(cx, lo);
                let outer = outer.as_ref().unwrap_or(cx);
                for s in init {
                    self.exec(s, outer)?;
                }
                let mut guard = 0u64;
                while self.eval(c, outer)?.truthy() {
                    guard += 1;
                    if guard > 50_000_000 {
                        return self.unsupported("a loop ran more than 50 million times");
                    }
                    match self.block(body, lb, outer) {
                        Err(Ctl::Brk(None)) => break,
                        Err(Ctl::Cont(l)) if continues(&l, label) => {}
                        other => other?,
                    }
                    self.eval(step, outer)?;
                }
                Ok(())
            }
            S::While { c, body, l } => {
                while self.eval(c, cx)?.truthy() {
                    match self.block(body, l, cx) {
                        Err(Ctl::Brk(None)) => break,
                        Err(Ctl::Cont(l)) if continues(&l, label) => {}
                        other => other?,
                    }
                }
                Ok(())
            }
            S::Do { c, body, l } => {
                loop {
                    match self.block(body, l, cx) {
                        Err(Ctl::Brk(None)) => break,
                        Err(Ctl::Cont(l)) if continues(&l, label) => {}
                        other => other?,
                    }
                    if !self.eval(c, cx)?.truthy() {
                        break;
                    }
                }
                Ok(())
            }
            S::Break { label } => Err(Ctl::Brk(label.clone())),
            S::Continue { label } => Err(Ctl::Cont(label.clone())),
            S::Throw { v } => Err(Ctl::Throw(self.eval(v, cx)?)),
            S::Try {
                body,
                param,
                handler,
                fin,
                lb,
                lc,
                lf,
            } => {
                let mut result = self.block(body, lb, cx);
                if let (Err(Ctl::Throw(err)), Some(h)) = (&result, handler) {
                    if self.is_unsupported(err) {
                        // Code the translation cannot run is never swallowed by the app's own `catch`.
                    } else {
                        let err = err.clone();
                        let inner = self.scoped(cx, lc);
                        let inner = inner.as_ref().unwrap_or(cx);
                        if let Some(p) = param {
                            self.bind(p, err, inner, true)?;
                        }
                        result = self.exec_body(h, inner);
                    }
                }
                if let (Some(f), false) = (fin, matches!(result, Err(Ctl::Abandon))) {
                    // What the `try` ends with waits while the `finally` runs, which may stop a generator.
                    let _held = match &result {
                        Err(Ctl::Throw(v) | Ctl::Ret(v)) => Some(self.held.hold(v)),
                        _ => None,
                    };
                    self.block(f, lf, cx)?;
                }
                result
            }
            S::Switch { v, cases, l } => {
                let value = self.eval(v, cx)?;
                let _held = self.held.hold(&value);
                let inner = self.scoped(cx, l);
                let inner = inner.as_ref().unwrap_or(cx);
                let mut start = None;
                for (i, c) in cases.iter().enumerate() {
                    if let Some(t) = &c.test {
                        if strict_eq(&self.eval(t, inner)?, &value) {
                            start = Some(i);
                            break;
                        }
                    }
                }
                if start.is_none() {
                    start = cases.iter().position(|c| c.test.is_none());
                }
                if let Some(start) = start {
                    for c in &cases[start..] {
                        match self.exec_body(&c.body, inner) {
                            Err(Ctl::Brk(None)) => return Ok(()),
                            other => other?,
                        }
                    }
                }
                Ok(())
            }
            S::Label { label: name, body } => {
                let done = match &**body {
                    [one] if super::compile::is_loop(one) => self.exec_at(one, cx, Some(name)),
                    _ => self.exec_body(body, cx),
                };
                match done {
                    Err(Ctl::Brk(Some(l))) if &l == name => Ok(()),
                    other => other,
                }
            }
        }
    }

    pub fn is_unsupported(&self, v: &V) -> bool {
        match v {
            // Neither a gap in translation nor a suspended render is the application's error to catch.
            V::Obj(o) => {
                matches!(o.own("name"), Some(Slot::Data(V::Str(s))) if &*s == "LyiteUnsupported" || &*s == "LyiteSuspended")
            }
            _ => false,
        }
    }

    // ---- expressions -----------------------------------------------------------------------------------------
    /// Evaluates an expression. The leaves (a variable, a primitive, `this`), half of what a render evaluates, are
    /// read inline, without the frame the other expressions need; the commonest of the others are answered in
    /// `eval_inner`, and everything else goes to `eval_full`, whose large frame would otherwise be paid for on
    /// every addition.
    #[inline(always)]
    pub fn eval(&self, e: &E, cx: &Cx) -> R<V> {
        match e {
            E::Var { n, r: cell } => {
                if let Some(r) = cell.get() {
                    if let Some(v) = cx.scope.get_resolved(r, n) {
                        return Ok(v);
                    }
                }
                self.eval_full(e, cx)
            }
            E::Lit(Lit::Prim(v)) => Ok(v.clone()),
            E::This => Ok(cx.this.clone()),
            _ if self.held.here(self.depth.get()) => self.eval_held(e, cx),
            _ => self.eval_inner(e, cx),
        }
    }

    /// An operand of an expression a generator's body may stop in (see `generator::Held`): what it works out is
    /// kept until the expression it is part of ends, so the collector reaches it while the body is stopped.
    #[inline(never)]
    fn eval_held(&self, e: &E, cx: &Cx) -> R<V> {
        let mark = self.held.mark();
        let r = self.eval_inner(e, cx);
        self.held.truncate(mark);
        if let Ok(v @ V::Obj(_)) = &r {
            self.held.push(v.clone());
        }
        r
    }

    #[inline(never)]
    fn eval_inner(&self, e: &E, cx: &Cx) -> R<V> {
        match e {
            E::Ref { g, .. } => {
                let known = g.get().and_then(|&i| self.globals.borrow()[i].clone());
                match known {
                    Some(v) => Ok(v),
                    None => self.eval_full(e, cx),
                }
            }
            E::Bin { op, a, b } => {
                let l = self.eval(a, cx)?;
                let r = self.eval(b, cx)?;
                if let (V::Num(x), V::Num(y)) = (&l, &r) {
                    if let Some(v) = num_binary(op.code, *x, *y) {
                        return Ok(v);
                    }
                }
                self.binary(op, l, r)
            }
            // `i++` on a number variable: read, write back, no conversions.
            E::Update { op, prefix, t } => {
                if let E::Var { n, r: cell } = &**t {
                    if let Some(r) = cell.get() {
                        if let Some(V::Num(old)) = cx.scope.get_resolved(r, n) {
                            let new = if op.code == OpCode::Inc { old + 1.0 } else { old - 1.0 };
                            if cx.scope.set_resolved(r, n, V::Num(new)) {
                                return Ok(V::Num(if *prefix { new } else { old }));
                            }
                        }
                    }
                }
                self.eval_full(e, cx)
            }
            E::Assign { op, t, v } if !matches!(&**op, "&&=" | "||=" | "??=") => {
                let place = self.member(t, cx)?;
                let value = if op.code == OpCode::Assign {
                    self.eval(v, cx)?
                } else {
                    let cur = self.read_place(&place, t, cx)?;
                    let rhs = self.eval(v, cx)?;
                    let bop = &op[..op.len() - 1];
                    match (&cur, &rhs) {
                        (V::Num(x), V::Num(y)) if num_binary(op.bin, *x, *y).is_some() => {
                            num_binary(op.bin, *x, *y).unwrap()
                        }
                        _ => self.binary(bop, cur, rhs)?,
                    }
                };
                self.write_place(place, t, value.clone(), cx)?;
                Ok(value)
            }
            E::Get { .. } | E::Call { .. } => Ok(self.eval_chain(e, cx)?.unwrap_or(V::Undef)),
            E::Logic { op, a, b } => {
                let left = self.eval(a, cx)?;
                let use_left = match op.code {
                    OpCode::And => !left.truthy(),
                    OpCode::Or => left.truthy(),
                    _ => !left.is_nullish(),
                };
                if use_left {
                    Ok(left)
                } else {
                    self.eval(b, cx)
                }
            }
            E::Cond { c, t, e } => {
                if self.eval(c, cx)?.truthy() {
                    self.eval(t, cx)
                } else {
                    self.eval(e, cx)
                }
            }
            E::Un { op, a } if op.code == OpCode::Not => Ok(V::Bool(!self.eval(a, cx)?.truthy())),
            E::Un { op, a } if &**op == "typeof" => {
                let v = match &**a {
                    E::Var { n, r } => r
                        .get()
                        .map_or_else(|| cx.scope.lookup(n), |r| cx.scope.get_resolved(r, n)),
                    _ => Some(self.eval(a, cx)?),
                };
                Ok(V::Str(type_name(v.as_ref().map_or("undefined", V::type_of))))
            }
            E::Global { n } => Ok(self.global_value(n)),
            E::Undef => Ok(V::Undef),
            _ => self.eval_full(e, cx),
        }
    }

    #[inline(never)]
    pub(crate) fn eval_full(&self, e: &E, cx: &Cx) -> R<V> {
        match e {
            // A primitive is shared by every world; an object belongs to this one, so no other world can change it.
            E::Lit(Lit::Prim(v)) => Ok(v.clone()),
            E::Lit(l) => {
                // Found by address first: taking a hold on the literal only to look it up would write its count.
                let key = match l {
                    Lit::Prim(v) => return Ok(v.clone()),
                    Lit::Text(t) | Lit::File(t) => Rc::as_ptr(t) as *const u8 as usize,
                    Lit::Data(d) => Rc::as_ptr(d) as usize,
                };
                if let Some((o, _)) = self.lits.borrow().get(&key) {
                    return Ok(o.clone());
                }
                let made = match l {
                    Lit::Text(t) | Lit::File(t) => Made::Text(t.clone()),
                    Lit::Data(d) => Made::Data(d.clone()),
                    Lit::Prim(_) => unreachable!(),
                };
                debug_assert_eq!(made.key(), key);
                let o = match l {
                    Lit::Text(text) => V::from_json(&self.data(text)?),
                    Lit::File(file) => {
                        let text = self
                            .prog
                            .read_data(file)
                            .map_err(|e| Ctl::Throw(self.error("Error", &e)))?;
                        V::from_json(&self.data(&text)?)
                    }
                    Lit::Data(v) => V::from_json(v),
                    Lit::Prim(v) => v.clone(),
                };
                self.lits.borrow_mut().insert(key, (o.clone(), made));
                Ok(o)
            }
            E::Undef => Ok(V::Undef),
            E::Untranslated { what } => self.unsupported(what),
            E::Var { n, r } => match r
                .get()
                .map_or_else(|| cx.scope.lookup(n), |r| cx.scope.get_resolved(r, n))
            {
                Some(v) => Ok(v),
                None => Err(self.name_error(&cx.scope, n)),
            },
            E::This => Ok(cx.this.clone()),
            E::Super => match &cx.home {
                Some(h) => Ok(h.0.borrow().proto.clone().map(V::Obj).unwrap_or(V::Null)),
                None => self.type_error("'super' outside a method"),
            },
            E::Global { n } => Ok(self.global_value(n)),
            E::Host { n } => Ok(self.host_value(n)),
            E::React { n } => Ok(self.react_value(n)),
            E::Ref { id, g } => {
                let known = g.get().and_then(|&i| self.globals.borrow()[i].clone());
                match known {
                    Some(v) => Ok(v),
                    None => self.global(id),
                }
            }
            E::Get { .. } | E::Call { .. } => Ok(self.eval_chain(e, cx)?.unwrap_or(V::Undef)),
            E::SuperCall { a } => {
                let args = self.args(a, cx)?;
                let Some(class) = &cx.class else {
                    return self.type_error("super() outside a constructor");
                };
                let data = match &class.obj().unwrap().0.borrow().kind {
                    Kind::Class(d) => d.clone(),
                    _ => return self.type_error("super() outside a class"),
                };
                // A derived constructor holds its `this` in a variable: the parent's constructor may return another
                // object, which is `this` from here on, and the value `super(...)` gives.
                let mut this = cx.scope.lookup(DERIVED_THIS).unwrap_or_else(|| cx.this.clone());
                if let Some(parent) = &data.parent {
                    if let Some(other) = self.init_instance(parent, &this, args)? {
                        cx.scope.assign(DERIVED_THIS, other.clone());
                        this = other;
                    }
                }
                self.init_fields(&data, &this)?;
                Ok(this)
            }
            E::New { f, a } => {
                let fv = self.eval(f, cx)?;
                // Named as JavaScript names it (`Foo is not a constructor`), so the failing line can be found.
                if !matches!(fv, V::Obj(_)) {
                    return self.not_callable(f, &fv, "constructor");
                }
                let args = self.args(a, cx)?;
                self.construct(&fv, args)
            }
            E::Cond { c, t, e } => {
                if self.eval(c, cx)?.truthy() {
                    self.eval(t, cx)
                } else {
                    self.eval(e, cx)
                }
            }
            E::Un { op, a } => {
                if &**op == "typeof" {
                    if let E::Var { n, r } = &**a {
                        let v = r
                            .get()
                            .map_or_else(|| cx.scope.lookup(n), |r| cx.scope.get_resolved(r, n));
                        return match v {
                            Some(v) => Ok(V::str(v.type_of())),
                            // `typeof` of a name in its temporal dead zone throws, as a read does.
                            None if cx.scope.uninitialised(n) => Err(self.name_error(&cx.scope, n)),
                            None => Ok(V::str("undefined")),
                        };
                    }
                    return Ok(V::str(self.eval(a, cx)?.type_of()));
                }
                let v = self.eval(a, cx)?;
                Ok(match &**op {
                    "!" => V::Bool(!v.truthy()),
                    "-" => self.negate(&v)?,
                    "+" => V::Num(self.to_num(&v)?),
                    "~" => {
                        let v = self.to_primitive_number(&v)?;
                        match self.bigint_not(&v) {
                            Some(b) => b,
                            None => V::Num(!(to_i32(self.to_num(&v)?)) as f64),
                        }
                    }
                    _ => return self.unsupported(format!("operator {op}")),
                })
            }
            E::Update { op, prefix, t } => {
                let place = self.member(t, cx)?;
                let (old, new) = self.step(&self.read_place(&place, t, cx)?, &**op == "++")?;
                self.write_place(place, t, new.clone(), cx)?;
                Ok(if *prefix { new } else { old })
            }
            E::Seq { items } => {
                let mut last = V::Undef;
                for i in items {
                    last = self.eval(i, cx)?;
                }
                Ok(last)
            }
            E::Delete { t } => {
                if let E::Get { o, p, .. } = &**t {
                    let o = self.eval(o, cx)?;
                    let k = self.key(&self.eval(p, cx)?)?;
                    return self.delete_value(&o, &k);
                }
                Ok(V::Bool(true))
            }
            E::Assign { op, t, v } => {
                let place = self.member(t, cx)?;
                let value = match &**op {
                    "=" => self.eval(v, cx)?,
                    "&&=" | "||=" | "??=" => {
                        let cur = self.read_place(&place, t, cx)?;
                        let keep = match &**op {
                            "&&=" => !cur.truthy(),
                            "||=" => cur.truthy(),
                            _ => !cur.is_nullish(),
                        };
                        if keep {
                            return Ok(cur);
                        }
                        self.eval(v, cx)?
                    }
                    _ => {
                        let cur = self.read_place(&place, t, cx)?;
                        let rhs = self.eval(v, cx)?;
                        self.binary(&op[..op.len() - 1], cur, rhs)?
                    }
                };
                self.write_place(place, t, value.clone(), cx)?;
                Ok(value)
            }
            E::Logic { op, a, b } => {
                let left = self.eval(a, cx)?;
                let use_left = match &**op {
                    "&&" => !left.truthy(),
                    "||" => left.truthy(),
                    _ => !left.is_nullish(),
                };
                if use_left {
                    Ok(left)
                } else {
                    self.eval(b, cx)
                }
            }
            E::Bin { op, a, b } => {
                let l = self.eval(a, cx)?;
                let r = self.eval(b, cx)?;
                self.binary(op, l, r)
            }
            E::Chain { op, items } => {
                let Some((first, rest)) = items.split_first() else {
                    return Ok(V::Undef);
                };
                let mut left = self.eval(first, cx)?;
                for item in rest {
                    left = match op.code {
                        OpCode::And if !left.truthy() => return Ok(left),
                        OpCode::Or if left.truthy() => return Ok(left),
                        OpCode::Nullish if !left.is_nullish() => return Ok(left),
                        OpCode::And | OpCode::Or | OpCode::Nullish => self.eval(item, cx)?,
                        _ => {
                            let right = self.eval(item, cx)?;
                            self.binary(op, left, right)?
                        }
                    };
                }
                Ok(left)
            }
            E::Arr { items } => {
                let mut out = Vec::with_capacity(items.len());
                for i in items {
                    if let E::Spread { v } = i {
                        out.extend(self.iterate(&self.eval(v, cx)?)?);
                    } else {
                        out.push(self.eval(i, cx)?);
                    }
                }
                Ok(V::Obj(O::new(Kind::Array(out), None)))
            }
            E::Obj { props } => {
                let o = O::new(Kind::Plain, None);
                let o_v = V::Obj(o.clone());
                let _held = self.held.hold(&o_v);
                if !matches!(props.first(), Some(E::Spread { .. })) {
                    o.0.borrow_mut().props.reserve(props.len());
                }
                for p in props {
                    match p {
                        E::Prop { key, v } => {
                            let k = self.key(&self.eval(key, cx)?)?;
                            let value = self.eval(v, cx)?;
                            o.set_own_rc(&k, value);
                        }
                        E::Getter { key, func } | E::Setter { key, func } => {
                            let k = self.key(&self.eval(key, cx)?)?;
                            Scope::capture(&cx.scope);
                            let clo = Closure {
                                func: func.clone(),
                                env: cx.scope.clone(),
                                this: None,
                                home: None,
                            };
                            let f = V::Obj(O::new(Kind::Func(Shared::new(clo)), None));
                            // `get x()` and `set x(v)` of one literal make one property with both.
                            let (mut get, mut set) = match o.0.borrow().props.get(&k) {
                                Some(Slot::Accessor(a)) => (**a).clone(),
                                _ => (None, None),
                            };
                            if matches!(p, E::Getter { .. }) {
                                get = Some(f);
                            } else {
                                set = Some(f);
                            }
                            o.0.borrow_mut().props.insert(k, Slot::accessor(get, set));
                        }
                        E::Spread { v } => {
                            let src = self.eval(v, cx)?;
                            self.copy_props(&src, &o)?;
                        }
                        _ => return self.unsupported("object member"),
                    }
                }
                Ok(V::Obj(o))
            }
            E::Fn { func } => Ok(self.closure(func, cx)),
            E::Class { cls } => self.class(cls, cx, cls.name.as_deref().unwrap_or(""), None),
            E::El(el) => self.element(&el.ty, &el.props, &el.children, cx),
            E::Regex(re) => self.regex_from(&re.src, &re.flags, true),
            E::BigInt { v, parsed } => {
                let b = match parsed.get() {
                    Some(b) => b.clone(),
                    None => {
                        // A literal too large to hold is refused as `BigInt("…")` refuses one.
                        let b = super::bigint::BigInt::parse(v, 10).map_err(|e| {
                            let kind = if e == super::bigint::NotBigInt::TooLarge {
                                "RangeError"
                            } else {
                                "SyntaxError"
                            };
                            Ctl::Throw(self.error(kind, &format!("{v} is not a BigInt literal lyite can hold")))
                        })?;
                        parsed.get_or_init(|| Rc::new(b)).clone()
                    }
                };
                Ok(super::bigint::value((*b).clone()))
            }
            E::Tpl { parts } => {
                let mut out = String::new();
                for p in parts {
                    match p {
                        TplPart::Text(t) => out.push_str(t),
                        TplPart::Expr(e) => {
                            let v = self.eval(e, cx)?;
                            out.push_str(&self.to_str(&v)?);
                            self.string_size(out.len())?;
                        }
                    }
                }
                self.string_size(out.len())?;
                Ok(V::Str(Str::from(out)))
            }
            E::Await { v } => {
                let value = self.eval(v, cx)?;
                self.await_any(value)
            }
            E::Yield { v, d } => self.eval_yield(v.as_deref(), *d, cx),
            E::Import { ns: Some(ns), .. } => {
                if let E::Ns { id } = &**ns {
                    self.evaluate_module(id)?;
                }
                let value = self.eval(ns, cx)?;
                self.resolved(value)
            }
            E::Import { .. } => self.unsupported("import() of a module named at run time"),
            E::Ns { id } => Ok(self.namespace(id)),
            E::Prop { .. } | E::Getter { .. } | E::Setter { .. } | E::Spread { .. } | E::Pattern { .. } => {
                self.unsupported("misplaced expression")
            }
        }
    }

    /// An object's own keys, in order. A Proxy answers through its `ownKeys` trap, or with its target's keys.
    pub fn own_keys(&self, o: &O) -> R<Vec<Str>> {
        let proxy = match &o.0.borrow().kind {
            Kind::Proxy(p) => Some((p.0.clone(), p.1.clone())),
            _ => None,
        };
        let Some((target, handler)) = proxy else {
            return Ok(o.keys());
        };
        let trap = self.get_str(&handler, "ownKeys")?;
        if trap.is_nullish() {
            return match &target {
                V::Obj(t) => self.own_keys(t),
                _ => Ok(vec![]),
            };
        }
        let list = self.call(&trap, handler, vec![target])?;
        Ok(self
            .iterate(&list)?
            .into_iter()
            .filter_map(|k| match k {
                V::Str(s) => Some(s),
                V::Obj(ref o) if matches!(o.0.borrow().kind, Kind::Symbol(_)) => self.key(&k).ok(),
                _ => None,
            })
            .collect())
    }

    /// The keys a `for…in` loop visits, in order: the object's own enumerable keys, then those of each prototype,
    /// a key seen at a nearer level (enumerable or not) never again.
    pub(crate) fn for_in_keys(&self, target: &V) -> R<Vec<Str>> {
        let o = match target {
            V::Obj(o) => o.clone(),
            V::Str(s) => return Ok((0..self.utf16_len(s)).map(|i| Str::from(i.to_string())).collect()),
            _ => return Ok(vec![]),
        };
        if o.0.borrow().proto.is_none() {
            let mut keys = self.own_keys(&o)?;
            keys.retain(|k| !k.starts_with("@@"));
            return Ok(keys);
        }
        let mut out = Vec::new();
        let mut seen: HashSet<Str> = HashSet::new();
        let mut cur = Some(o);
        while let Some(c) = cur {
            if matches!(c.0.borrow().kind, Kind::Proxy(..)) {
                // A proxy answers its own keys through its trap; what is above it is not looked at.
                for k in self.own_keys(&c)? {
                    if !k.starts_with("@@") && seen.insert(k.clone()) {
                        out.push(k);
                    }
                }
                break;
            }
            let all = c.all_keys();
            let d = c.0.borrow();
            for k in all {
                // A symbol key is never visited.
                if k.starts_with("@@") {
                    continue;
                }
                if seen.insert(k.clone()) && !d.is_hidden(&k) {
                    out.push(k);
                }
            }
            cur = d.proto.clone();
        }
        Ok(out)
    }

    /// Whether a `for…in` loop still visits `key`: a key deleted before its turn is skipped.
    pub(crate) fn for_in_has<'k>(&self, target: &V, key: impl Into<Hashed<'k>>) -> bool {
        let hk = key.into();
        let key = hk.text;
        let V::Obj(o) = target else { return true };
        let mut cur = Some(o.clone());
        while let Some(c) = cur {
            let d = c.0.borrow();
            match &d.kind {
                Kind::Proxy(..) => return true,
                Kind::Array(items) if key.parse::<usize>().is_ok_and(|i| i < items.len()) => return true,
                Kind::Bytes(_) => {
                    let n = Interp::typed_len(&c);
                    if let (Some(n), Ok(i)) = (n, key.parse::<usize>()) {
                        return i < n;
                    }
                }
                _ => {}
            }
            if d.props.contains_key(&hk) {
                return true;
            }
            cur = d.proto.clone();
        }
        false
    }

    pub fn copy_props(&self, src: &V, into: &O) -> R<()> {
        self.copy_props_room(src, into, 0)
    }

    /// `copy_props` into an object that gets `room` more properties after these.
    pub fn copy_props_room(&self, src: &V, into: &O, room: usize) -> R<()> {
        match src {
            V::Obj(s) => {
                // Into a new object from a plain one holding only data and no index keys: the same table, copied
                // whole, in the same order the key-by-key copy below would give.
                {
                    let from = s.0.borrow();
                    let simple = matches!(from.kind, Kind::Plain)
                        && from.attrs.is_none()
                        && from.props.iter().all(|(k, v)| {
                            matches!(v, Slot::Data(_))
                                && !k.as_bytes().first().is_some_and(u8::is_ascii_digit)
                                && !k.starts_with("@@")
                        });
                    if simple && !s.ptr_eq(into) {
                        let mut to = into.0.borrow_mut();
                        if to.props.is_empty() {
                            to.props = from.props.clone_with_room(room);
                        } else {
                            // The same keys in the same order `own_keys` would give, each set as the copy does.
                            to.props.reserve(from.props.len() + room);
                            for (k, v) in from.props.iter() {
                                to.props.insert(k.clone(), v.clone());
                            }
                        }
                        return Ok(());
                    }
                }
                if matches!(s.0.borrow().kind, Kind::Wtf(_)) {
                    self.spread_units(src, into);
                    return Ok(());
                }
                let keys = self.own_keys(s)?;
                for k in keys {
                    // An own data property is copied as it is; anything else (a getter, an array item, a proxy) is read.
                    let own = match s.0.borrow().props.get(&k) {
                        Some(Slot::Data(v)) => Some(v.clone()),
                        _ => None,
                    };
                    let v = match own {
                        Some(v) if !matches!(s.0.borrow().kind, Kind::Proxy(..)) => v,
                        _ => self.get_str(src, &k)?,
                    };
                    into.set_own_rc(&k, v);
                }
            }
            V::Str(_) => self.spread_units(src, into),
            _ => {}
        }
        Ok(())
    }

    /// `{...string}`: one property per code unit, as an index reads it.
    #[cold]
    fn spread_units(&self, src: &V, into: &O) {
        let units = src.units().unwrap_or_default();
        for (i, c) in units.iter().enumerate() {
            into.set_own(&i.to_string(), V::from_units(&[*c]));
        }
    }

    pub fn args(&self, list: &[E], cx: &Cx) -> R<Vec<V>> {
        let mut out = Vec::with_capacity(list.len());
        for a in list {
            if let E::Spread { v } = a {
                out.extend(self.iterate(&self.eval(v, cx)?)?);
            } else {
                out.push(self.eval(a, cx)?);
            }
        }
        Ok(out)
    }

    /// A property read or a call that may be part of an optional chain: `None` means the chain stopped at a
    /// nullish value and the whole expression is `undefined`.
    fn eval_chain(&self, e: &E, cx: &Cx) -> R<Option<V>> {
        match e {
            E::Get { o, p, opt, chain } => {
                let base = if *chain && matches!(**o, E::Get { .. } | E::Call { .. }) {
                    match self.eval_chain(o, cx)? {
                        Some(v) => v,
                        None => return Ok(None),
                    }
                } else {
                    self.eval(o, cx)?
                };
                if *opt && base.is_nullish() {
                    return Ok(None);
                }
                let key = self.eval(p, cx)?;
                if matches!(**o, E::Super) {
                    let k = self.key(&key)?;
                    return Ok(Some(self.get_from(&base, &k, &cx.this)?));
                }
                if let (V::Obj(ob), V::Str(k)) = (&base, &key) {
                    if let Some(v) = ob.plain_get(k) {
                        return Ok(Some(v));
                    }
                }
                Ok(Some(self.get(&base, &key)?))
            }
            E::Call { f, a, opt, chain } => {
                // A method call keeps the object as `this`.
                if let E::Get {
                    o,
                    p,
                    opt: gopt,
                    chain: gchain,
                } = &**f
                {
                    let base = if *gchain && matches!(**o, E::Get { .. } | E::Call { .. }) {
                        match self.eval_chain(o, cx)? {
                            Some(v) => v,
                            None => return Ok(None),
                        }
                    } else {
                        self.eval(o, cx)?
                    };
                    if *gopt && base.is_nullish() {
                        return Ok(None);
                    }
                    let key = self.key(&self.eval(p, cx)?)?;
                    let is_super = matches!(**o, E::Super);
                    let this = if is_super { cx.this.clone() } else { base.clone() };
                    let func = if is_super {
                        self.get_from(&base, &key, &cx.this)?
                    } else {
                        match self.method(&base, &key)? {
                            Callee::Value(v) => v,
                            // A built-in method is called as it is, without a function object made for it.
                            Callee::Native(n) => {
                                let args = self.args(a, cx)?;
                                return Ok(Some(self.call_native(n, this, &args)?));
                            }
                        }
                    };
                    if *opt && func.is_nullish() {
                        return Ok(None);
                    }
                    if !matches!(func, V::Obj(_)) {
                        return self.not_a_method(o, &base, &key, &func);
                    }
                    let args = self.args(a, cx)?;
                    return Ok(Some(self.call(&func, this, args)?));
                }
                let func = if *chain && matches!(**f, E::Get { .. } | E::Call { .. }) {
                    match self.eval_chain(f, cx)? {
                        Some(v) => v,
                        None => return Ok(None),
                    }
                } else {
                    self.eval(f, cx)?
                };
                if *opt && func.is_nullish() {
                    return Ok(None);
                }
                if !matches!(func, V::Obj(_)) {
                    return self.not_callable(f, &func, "function");
                }
                let args = self.args(a, cx)?;
                Ok(Some(self.call(&func, V::Undef, args)?))
            }
            _ => Ok(Some(self.eval(e, cx)?)),
        }
    }

    /// The object and the key of a property written as a place (`o[k]`), each worked out once, so that reading
    /// the place and writing it back (`o[i++] += 1`) evaluate neither twice; `None` for any other place.
    pub(crate) fn member(&self, t: &E, cx: &Cx) -> R<Option<(V, Str)>> {
        match t {
            // A name or `this` and a key written in the code have nothing to evaluate twice.
            E::Get { o, p, .. }
                if !(matches!(**o, E::Super) || matches!(**o, E::Var { .. } | E::This) && matches!(**p, E::Lit(_))) =>
            {
                let obj = self.eval(o, cx)?;
                let key = self.key(&self.eval(p, cx)?)?;
                Ok(Some((obj, key)))
            }
            _ => Ok(None),
        }
    }

    /// The value of a place, from the one `member` worked out when there is one.
    pub(crate) fn read_place(&self, place: &Option<(V, Str)>, t: &E, cx: &Cx) -> R<V> {
        match place {
            Some((o, k)) => self.get(o, &V::Str(k.clone())),
            None => self.eval(t, cx),
        }
    }

    /// Writes a place, the one `member` worked out when there is one.
    pub(crate) fn write_place(&self, place: Option<(V, Str)>, t: &E, value: V, cx: &Cx) -> R<()> {
        match place {
            Some((o, k)) => self.set_rc(&o, &k, value),
            None => self.assign_to(t, value, cx),
        }
    }

    pub(crate) fn assign_to(&self, t: &E, value: V, cx: &Cx) -> R<()> {
        match t {
            E::Var { n, r } => {
                let done = match r.get() {
                    Some(r) => cx.scope.set_resolved(r, n, value),
                    None => cx.scope.assign(n, value),
                };
                if !done {
                    return Err(self.name_error(&cx.scope, n));
                }
                Ok(())
            }
            E::Get { o, p, .. } => {
                let obj = self.eval(o, cx)?;
                let key = self.key(&self.eval(p, cx)?)?;
                self.set_rc(&obj, &key, value)
            }
            E::Pattern { pat } => self.bind(pat, value, cx, false),
            // A module-level `let`: initialised first, as the module would be before any function runs.
            E::Ref { id, g } => {
                // Its place is known from when the code was laid out: one that has its value already is written
                // there, with no lookup by name.
                if let Some(&i) = g.get() {
                    // What it held is let go of once the globals are free again.
                    let mut globals = self.globals.borrow_mut();
                    if let Some(slot) = &mut globals[i] {
                        let held = std::mem::replace(slot, value);
                        drop(globals);
                        drop(held);
                        return Ok(());
                    }
                }
                self.global(id)?;
                self.set_global(id, value);
                Ok(())
            }
            _ => self.unsupported("assignment target"),
        }
    }

    // ---- operators -------------------------------------------------------------------------------------------
    pub fn binary(&self, op: &str, l: V, r: V) -> R<V> {
        if let Some(v) = self.bigint_binary(op, &l, &r)? {
            return Ok(v);
        }
        Ok(match op {
            "+" => {
                let lp = self.to_primitive(&l)?;
                let rp = self.to_primitive(&r)?;
                if matches!(lp, V::Str(_)) || matches!(rp, V::Str(_)) {
                    if matches!(lp, V::Obj(_)) || matches!(rp, V::Obj(_)) {
                        return self.join_units(&lp, &rp);
                    }
                    let (a, b) = (self.to_str(&lp)?, self.to_str(&rp)?);
                    self.string_size(a.len() + b.len())?;
                    V::Str(super::value::concat(&a, &b))
                } else if super::value::wtf_of(&lp).is_some() || super::value::wtf_of(&rp).is_some() {
                    return self.join_units(&lp, &rp);
                } else {
                    V::Num(lp.num() + rp.num())
                }
            }
            "-" => V::Num(self.to_num(&l)? - self.to_num(&r)?),
            "*" => V::Num(self.to_num(&l)? * self.to_num(&r)?),
            "/" => V::Num(self.to_num(&l)? / self.to_num(&r)?),
            "%" => V::Num(self.to_num(&l)? % self.to_num(&r)?),
            "**" => V::Num(self.to_num(&l)?.powf(self.to_num(&r)?)),
            "===" => V::Bool(strict_eq(&l, &r)),
            "!==" => V::Bool(!strict_eq(&l, &r)),
            "==" => V::Bool(self.loose_eq(&l, &r)?),
            "!=" => V::Bool(!self.loose_eq(&l, &r)?),
            "<" | ">" | "<=" | ">=" => {
                let lp = self.to_primitive_number(&l)?;
                let rp = self.to_primitive_number(&r)?;
                let ord = if let (V::Str(a), V::Str(b)) = (&lp, &rp) {
                    Some(utf16_cmp(a, b))
                } else {
                    lp.num().partial_cmp(&rp.num())
                };
                V::Bool(match (op, ord) {
                    (_, None) => false,
                    ("<", Some(o)) => o.is_lt(),
                    (">", Some(o)) => o.is_gt(),
                    ("<=", Some(o)) => o.is_le(),
                    (_, Some(o)) => o.is_ge(),
                })
            }
            "&" => V::Num((to_i32(self.to_num(&l)?) & to_i32(self.to_num(&r)?)) as f64),
            "|" => V::Num((to_i32(self.to_num(&l)?) | to_i32(self.to_num(&r)?)) as f64),
            "^" => V::Num((to_i32(self.to_num(&l)?) ^ to_i32(self.to_num(&r)?)) as f64),
            "<<" => V::Num((to_i32(self.to_num(&l)?).wrapping_shl(to_u32(self.to_num(&r)?) & 31)) as f64),
            ">>" => V::Num((to_i32(self.to_num(&l)?) >> (to_u32(self.to_num(&r)?) & 31)) as f64),
            ">>>" => V::Num((to_u32(self.to_num(&l)?) >> (to_u32(self.to_num(&r)?) & 31)) as f64),
            "in" => {
                let k = self.key(&l)?;
                V::Bool(self.has_prop(&r, &k)?)
            }
            "instanceof" => V::Bool(self.instance_of(&l, &r)?),
            _ => return self.unsupported(format!("operator {op}")),
        })
    }

    fn is_symbol(o: &O) -> bool {
        matches!(o.0.borrow().kind, Kind::Symbol(_))
    }

    fn loose_eq(&self, a: &V, b: &V) -> R<bool> {
        Ok(match (a, b) {
            (V::Undef | V::Null, V::Undef | V::Null) => true,
            (V::Undef | V::Null, _) | (_, V::Undef | V::Null) => false,
            (V::Obj(x), V::Obj(y)) if x.ptr_eq(y) || super::bigint::same(x, y) => true,
            // A string with a lone surrogate is equal only to itself: no other string, and no number, as it is NaN.
            (V::Obj(_), _) | (_, V::Obj(_))
                if super::value::wtf_of(a).is_some() || super::value::wtf_of(b).is_some() =>
            {
                false
            }
            // A symbol is a primitive held in an object: equal to an object only through what that converts to,
            // and to no other primitive.
            // The other side is converted once: only a symbol can then be equal, and a primitive held in an object
            // (a BigInt) is not, so the comparison never turns back on itself.
            (V::Obj(x), V::Obj(y)) => match (Self::is_symbol(x), Self::is_symbol(y)) {
                (true, false) => match self.to_primitive(b)? {
                    V::Obj(p) if Self::is_symbol(&p) => Shared::ptr_eq(&x.0, &p.0),
                    _ => false,
                },
                (false, true) => match self.to_primitive(a)? {
                    V::Obj(p) if Self::is_symbol(&p) => Shared::ptr_eq(&p.0, &y.0),
                    _ => false,
                },
                _ => false,
            },
            (V::Obj(x), _) if Self::is_symbol(x) => false,
            (_, V::Obj(y)) if Self::is_symbol(y) => false,
            (V::Obj(_), _) => self.loose_eq(&self.to_primitive(a)?, b)?,
            (_, V::Obj(_)) => self.loose_eq(a, &self.to_primitive(b)?)?,
            (V::Str(x), V::Str(y)) => x == y,
            (V::Bool(_), _) | (_, V::Bool(_)) | (V::Num(_), _) | (_, V::Num(_)) => a.num() == b.num(),
        })
    }

    pub fn instance_of(&self, v: &V, class: &V) -> R<bool> {
        let Some(proto) = self.get_str(class, "prototype")?.obj().cloned() else {
            return Ok(false);
        };
        let mut cur = match v {
            V::Obj(o) => o.0.borrow().proto.clone(),
            _ => return Ok(false),
        };
        // Built-in kinds answer for their own constructors.
        if let (V::Obj(o), Some(c)) = (v, class.obj()) {
            if let Kind::Native(n, _) = &c.0.borrow().kind {
                let d = o.0.borrow();
                // An error answers through its prototype chain, as a class that extends one does.
                let error_type = *n != "Error" && super::intrinsics::ERROR_TYPES.contains(n);
                // So does a typed array, a buffer or a view, whose prototype is always set.
                if error_type
                    || (*n == "Error" && !matches!(d.kind, Kind::Error))
                    || (matches!(d.kind, Kind::Bytes(_) | Kind::Plain) && super::typed::is_typed_native(n))
                {
                    drop(d);
                } else {
                    let own = match *n {
                        "Array" => Some(matches!(d.kind, Kind::Array(_))),
                        "Map" => Some(matches!(d.kind, Kind::Map(_))),
                        "Set" => Some(matches!(d.kind, Kind::Set(_))),
                        "Date" => Some(matches!(d.kind, Kind::Date(_))),
                        "RegExp" => Some(matches!(d.kind, Kind::Regex(..))),
                        "Error" => Some(true),
                        "Object" => Some(true),
                        "URL" => Some(d.props.contains_key("@@href")),
                        "Promise" => Some(matches!(d.kind, Kind::Promise(_))),
                        // A primitive in an object: `new Number(1)`, `Object('a')`, `Object(1n)`.
                        "Number" => Some(matches!(d.kind, Kind::Prim(V::Num(_)))),
                        "String" => Some(matches!(d.kind, Kind::Prim(V::Str(_)))),
                        "Boolean" => Some(matches!(d.kind, Kind::Prim(V::Bool(_)))),
                        "BigInt" => Some(matches!(&d.kind, Kind::Prim(p) if super::bigint::is_bigint(p))),
                        "URLSearchParams" => Some(d.props.contains_key("@@list")),
                        "Request" => Some(d.props.contains_key("@@request")),
                        "Response" => Some(d.props.contains_key("@@response")),
                        "Headers" => Some(d.props.contains_key("@@headers")),
                        "Function" => Some(matches!(
                            d.kind,
                            Kind::Func(_) | Kind::Native(..) | Kind::Class(_) | Kind::Bound(..)
                        )),
                        // Any other constructor (`Intl.Segmenter`, …) answers through the prototype chain.
                        _ => None,
                    };
                    if let Some(own) = own {
                        return Ok(own);
                    }
                }
            }
        }
        if cur.is_none() {
            cur = v.obj().and_then(|o| self.proto_of(o));
        }
        while let Some(p) = cur {
            if p.ptr_eq(&proto) {
                return Ok(true);
            }
            cur = self.proto_of(&p);
        }
        Ok(false)
    }

    // ---- conversions -----------------------------------------------------------------------------------------
    /// A value as a primitive with the number hint, as `<` and `Number()` ask for it: a date gives its time.
    pub fn to_primitive_number(&self, v: &V) -> R<V> {
        if let V::Obj(o) = v {
            if !self.patched.get() && matches!(o.0.borrow().kind, Kind::Date(_)) {
                return Ok(V::Num(v.num()));
            }
        }
        self.to_primitive_hint(v, "number")
    }

    pub fn to_primitive(&self, v: &V) -> R<V> {
        self.to_primitive_hint(v, "default")
    }

    /// `ToPrimitive`'s first step: an object's own `[Symbol.toPrimitive]`, called with the hint.
    fn exotic_to_primitive(&self, o: &O, v: &V, hint: &str) -> R<Option<V>> {
        let Some(f) = self.user_method_got(o, "@@Symbol.toPrimitive")? else {
            return Ok(None);
        };
        let r = self.call(&f, v.clone(), vec![V::str(hint)])?;
        if !Self::is_primitive(&r) {
            return self.type_error("Cannot convert object to primitive value");
        }
        Ok(Some(r))
    }

    /// Whether a value is a primitive: a symbol, a BigInt and a string with a lone surrogate are held in objects
    /// here, and are primitives all the same.
    fn is_primitive(v: &V) -> bool {
        match v {
            V::Obj(x) => matches!(x.0.borrow().kind, Kind::Symbol(_) | Kind::BigInt(_) | Kind::Wtf(_)),
            _ => true,
        }
    }

    fn to_primitive_hint(&self, v: &V, hint: &str) -> R<V> {
        let V::Obj(o) = v else { return Ok(v.clone()) };
        if matches!(o.0.borrow().kind, Kind::BigInt(_) | Kind::Wtf(_) | Kind::Symbol(_)) {
            return Ok(v.clone());
        }
        if let Some(r) = self.exotic_to_primitive(o, v, hint)? {
            return Ok(r);
        }
        let is_date = matches!(o.0.borrow().kind, Kind::Date(_));
        if is_date {
            return Ok(V::Str(self.to_str(v)?));
        }
        let prim = match &o.0.borrow().kind {
            Kind::Prim(p) => Some(p.clone()),
            _ => None,
        };
        if let Some(p) = prim {
            if !self.patched.get() {
                return Ok(p);
            }
            // A wrapper's `valueOf` and `toString`, wherever they come from.
            for name in ["valueOf", "toString"] {
                let f = self.get_str(v, name)?;
                if f.obj().is_some_and(|f| f.is_callable()) {
                    let r = self.call(&f, v.clone(), vec![])?;
                    if Self::is_primitive(&r) {
                        return Ok(r);
                    }
                }
            }
            return self.type_error("Cannot convert object to primitive value");
        }
        // A class with its own toString / valueOf.
        let order = if hint == "string" {
            ["toString", "valueOf"]
        } else {
            ["valueOf", "toString"]
        };
        for name in order {
            if let Some(f) = self.user_method_got(o, name)? {
                let r = self.call(&f, v.clone(), vec![])?;
                if Self::is_primitive(&r) {
                    return Ok(r);
                }
            }
        }
        if self.shadowed(o, "toString") {
            // `toString` replaced by something that cannot be called, and `valueOf` gave no primitive.
            return self.type_error("Cannot convert object to primitive value");
        }
        Ok(V::Str(self.to_str(v)?))
    }

    /// Whether the object's own chain sets `name` to something that cannot be called, hiding the built-in one.
    fn shadowed(&self, o: &O, name: &str) -> bool {
        let mut cur = Some(o.clone());
        while let Some(c) = cur {
            if let Some(Slot::Data(f)) = c.own(name) {
                return !f.obj().is_some_and(|x| x.is_callable());
            }
            cur = c.0.borrow().proto.clone();
        }
        false
    }

    fn user_method(&self, o: &O, name: &str) -> Option<V> {
        let mut cur = Some(o.clone());
        while let Some(c) = cur {
            if let Some(Slot::Data(f)) = c.own(name) {
                if f.obj().map(|x| x.is_callable()).unwrap_or(false) {
                    return Some(f);
                }
                return None;
            }
            cur = c.0.borrow().proto.clone();
        }
        None
    }

    /// `user_method`, where a getter is called to give the method, as `GetMethod` calls it.
    fn user_method_got(&self, o: &O, name: &str) -> R<Option<V>> {
        let mut cur = Some(o.clone());
        while let Some(c) = cur {
            match c.own(name) {
                Some(Slot::Data(f)) => return Ok(f.obj().is_some_and(|x| x.is_callable()).then_some(f)),
                Some(Slot::Accessor(a)) => {
                    let Some(get) = a.0 else { return Ok(None) };
                    let f = self.call(&get, V::Obj(o.clone()), vec![])?;
                    return Ok(f.obj().is_some_and(|x| x.is_callable()).then_some(f));
                }
                None => {}
            }
            cur = c.0.borrow().proto.clone();
        }
        Ok(None)
    }

    pub fn to_num(&self, v: &V) -> R<f64> {
        if super::bigint::is_bigint(v) {
            return Err(Ctl::Throw(
                self.error("TypeError", "Cannot convert a BigInt value to a number"),
            ));
        }
        match v {
            V::Obj(o) if matches!(o.0.borrow().kind, Kind::Symbol(_)) => {
                self.type_error("Cannot convert a Symbol value to a number")
            }
            V::Obj(_) => {
                let p = self.to_primitive_number(v)?;
                if matches!(&p, V::Obj(o) if matches!(o.0.borrow().kind, Kind::Symbol(_))) {
                    return self.type_error("Cannot convert a Symbol value to a number");
                }
                Ok(p.num())
            }
            _ => Ok(v.num()),
        }
    }

    fn inherits_error(&self, o: &O) -> bool {
        let Some(V::Obj(error)) = self.natives.borrow().get("Error.prototype").cloned() else {
            return false;
        };
        let mut cur = o.0.borrow().proto.clone();
        while let Some(p) = cur {
            if p.ptr_eq(&error) {
                return true;
            }
            cur = p.0.borrow().proto.clone();
        }
        false
    }

    pub fn to_str(&self, v: &V) -> R<Str> {
        Ok(match v {
            V::Undef => Str::from("undefined"),
            V::Null => Str::from("null"),
            V::Bool(b) => Str::from(if *b { "true" } else { "false" }),
            V::Num(n) => Str::from(num_to_str(*n)),
            V::Str(s) => s.clone(),
            V::Obj(o) => {
                if let Some(b) = super::bigint::of(v) {
                    return Ok(Str::from(b.to_string_radix(10)));
                }
                if let Some(u) = super::value::wtf_of(v) {
                    return Ok(super::value::lossy(&u));
                }
                if let Some(r) = self.exotic_to_primitive(o, v, "string")? {
                    return self.to_str(&r);
                }
                if let Some(f) = self.user_method_got(o, "toString")? {
                    let r = self.call(&f, v.clone(), vec![])?;
                    if !matches!(r, V::Obj(_)) {
                        return self.to_str(&r);
                    }
                    // `toString` gave an object: `valueOf` may still give a primitive.
                    if let Some(f) = self.user_method_got(o, "valueOf")? {
                        let r = self.call(&f, v.clone(), vec![])?;
                        if !matches!(r, V::Obj(_)) {
                            return self.to_str(&r);
                        }
                    }
                    return self.type_error("Cannot convert object to primitive value");
                }
                if self.shadowed(o, "toString") {
                    if let Some(f) = self.user_method(o, "valueOf") {
                        let r = self.call(&f, v.clone(), vec![])?;
                        if !matches!(r, V::Obj(_)) {
                            return self.to_str(&r);
                        }
                    }
                    return self.type_error("Cannot convert object to primitive value");
                }
                if matches!(o.0.borrow().kind, Kind::Symbol(_)) {
                    return self.type_error("Cannot convert a Symbol value to a string");
                }
                let kind_text = {
                    let d = o.0.borrow();
                    match &d.kind {
                        Kind::Array(_) if d.item_accessors() => {
                            drop(d);
                            Err(self.read_items(o)?)
                        }
                        Kind::Array(items) => Err(items.clone()),
                        Kind::Bytes(_) if Interp::typed_len(o).is_some() => {
                            Err(Interp::typed_values(o).unwrap_or_default())
                        }
                        Kind::Regex(rx) => Ok(format!(
                            "/{}/{}",
                            super::regexp::escape_source(&rx.src),
                            super::regexp::canonical_flags(&rx.flags)
                        )),
                        Kind::Date(t) => Ok(super::builtins::date_to_string(*t)),
                        Kind::Error => Ok(String::new()),
                        Kind::Func(_) | Kind::Native(..) | Kind::Class(_) | Kind::Bound(..) => {
                            drop(d);
                            return Ok(self.function_text(v).unwrap_or_default().into());
                        }
                        Kind::Prim(p) => {
                            let p = p.clone();
                            drop(d);
                            return self.to_str(&p);
                        }
                        // An instance of a class that extends an error type is written as an error is.
                        _ if self.inherits_error(o) => Ok(String::new()),
                        _ => Ok("[object Object]".into()),
                    }
                };
                match kind_text {
                    Err(items) => {
                        let _depth = self.enter()?;
                        let mut total = 0usize;
                        let mut parts = Vec::with_capacity(items.len());
                        for i in items {
                            let part: Str = if i.is_nullish() {
                                Str::from("")
                            } else {
                                self.to_str(&i)?
                            };
                            total = total.saturating_add(part.len() + 1);
                            self.string_size(total)?;
                            parts.push(part);
                        }
                        Str::from(parts.join(","))
                    }
                    Ok(t) if t.is_empty() => {
                        let name = self.to_str(&self.get_str(v, "name")?)?;
                        let msg = self.to_str(&self.get_str(v, "message")?)?;
                        Str::from(if msg.is_empty() {
                            name.to_string()
                        } else {
                            format!("{name}: {msg}")
                        })
                    }
                    Ok(t) => Str::from(t),
                }
            }
        })
    }

    pub fn key(&self, v: &V) -> R<Str> {
        match v {
            V::Str(s) => Ok(s.clone()),
            V::Obj(o) => {
                if let Kind::Symbol(d) = &o.0.borrow().kind {
                    return Ok(Str::from(format!("@@{d}")));
                }
                self.to_str(v)
            }
            _ => self.to_str(v),
        }
    }

    pub fn describe(&self, v: &V) -> String {
        match v {
            V::Undef => "undefined".into(),
            V::Null => "null".into(),
            V::Str(s) => format!("{s:?}"),
            V::Num(n) => num_to_str(*n),
            V::Bool(b) => b.to_string(),
            V::Obj(_) => format!("[{}]", v.type_of()),
        }
    }

    // ---- properties ------------------------------------------------------------------------------------------
    pub fn get(&self, target: &V, key: &V) -> R<V> {
        if let (V::Obj(o), V::Num(n)) = (target, key) {
            let d = o.0.borrow();
            match &d.kind {
                // An array with an accessor item reads its items by key, below.
                Kind::Array(items) if d.attrs.is_none() || !d.item_accessors() => {
                    let i = *n as usize;
                    if i as f64 == *n {
                        return Ok(items.get(i).cloned().unwrap_or(V::Undef));
                    }
                }
                Kind::Bytes(_) => {
                    if let Some(v) = self.typed_get_num(o, *n) {
                        return Ok(v);
                    }
                }
                _ => {}
            }
        }
        let k = self.key(key)?;
        self.get_from_h(target, &Hashed::from(&k), target)
    }

    pub fn get_str(&self, target: &V, key: &str) -> R<V> {
        self.get_from(target, key, target)
    }

    /// `target[key]` with `receiver` as `this` for getters (what `super.x` needs).
    #[inline]
    pub fn get_from<'k>(&self, target: &V, key: impl Into<Hashed<'k>>, receiver: &V) -> R<V> {
        self.get_from_h(target, &key.into(), receiver)
    }

    fn get_from_h(&self, target: &V, hk: &Hashed<'_>, receiver: &V) -> R<V> {
        let key = hk.text;
        match target {
            V::Undef | V::Null => self.type_error(format!(
                "Cannot read properties of {} (reading '{key}')",
                self.describe(target)
            )),
            V::Str(s) => {
                if key == "length" {
                    return Ok(V::Num(self.utf16_len(s) as f64));
                }
                if let Ok(i) = key.parse::<usize>() {
                    // A short ASCII string is its own units, one per byte.
                    if s.len() < 64 && s.is_ascii() {
                        return Ok(if i < s.len() { V::str(&s[i..=i]) } else { V::Undef });
                    }
                    return Ok(self
                        .units_of(s)
                        .get(i)
                        .map(|c| V::from_units(&[*c]))
                        .unwrap_or(V::Undef));
                }
                self.prim_member(target, key)
            }
            V::Num(_) | V::Bool(_) => self.prim_member(target, key),
            V::Obj(o) => {
                // Built-in kinds first: an array's length and items, a proxy's trap, a map's size.
                {
                    let d = o.0.borrow();
                    match &d.kind {
                        Kind::Array(items) => {
                            if key == "length" {
                                return Ok(V::Num(items.len() as f64));
                            }
                            if let Ok(i) = key.parse::<usize>() {
                                if d.attrs.is_some() && d.stored_attr(key) & super::value::ITEM_ACCESSOR != 0 {
                                    let getter = match d.props.get(key) {
                                        Some(Slot::Accessor(a)) => a.0.clone(),
                                        _ => None,
                                    };
                                    drop(d);
                                    return match getter {
                                        Some(g) => self.call(&g, receiver.clone(), vec![]),
                                        None => Ok(V::Undef),
                                    };
                                }
                                return Ok(items.get(i).cloned().unwrap_or(V::Undef));
                            }
                        }
                        Kind::Wtf(u) => {
                            if key == "length" {
                                return Ok(V::Num(u.len() as f64));
                            }
                            if let Ok(i) = key.parse::<usize>() {
                                return Ok(u.get(i).map(|c| V::from_units(&[*c])).unwrap_or(V::Undef));
                            }
                            drop(d);
                            return self.prim_member(target, key);
                        }
                        Kind::Proxy(p) => {
                            let (t, h) = (p.0.clone(), p.1.clone());
                            drop(d);
                            let trap = self.get_str(&h, "get")?;
                            if trap.is_nullish() {
                                return self.get_from_h(&t, hk, receiver);
                            }
                            return self.call(&trap, h, vec![t, self.key_value(key), receiver.clone()]);
                        }
                        Kind::Bytes(_) => {
                            drop(d);
                            if let Some(v) = self.typed_get(o, key) {
                                return Ok(v);
                            }
                            return self.get_from_chain(o, hk, receiver);
                        }
                        Kind::Map(m) if key == "size" => return Ok(V::Num(m.len() as f64)),
                        Kind::Set(s) if key == "size" => return Ok(V::Num(s.len() as f64)),
                        // `lastIndex` is the expression's own, kept in it until `defineProperty` gives it attributes.
                        // The flags and `source` are `RegExp.prototype`'s accessors: answered here while no built-in
                        // prototype has been changed, and `flags` through the accessor when the object has own
                        // properties that could stand for a flag.
                        Kind::Regex(rx) if !d.props.contains_key(key) => {
                            let (src, flags, last) = (&rx.src, &rx.flags, &rx.last);
                            if key == "lastIndex" {
                                return Ok(last.value());
                            }
                            if !self.patched.get() {
                                if key == "flags" && !d.props.is_empty() {
                                    drop(d);
                                    return self.call(&self.native("re.get.flags"), receiver.clone(), vec![]);
                                }
                                if let Some(v) = super::regexp::member(src, flags, key) {
                                    return Ok(v);
                                }
                            }
                        }
                        Kind::Class(c) => {
                            if key == "prototype" {
                                return Ok(V::Obj(c.prototype.clone()));
                            }
                            let gone = d.attrs.is_some() && d.stored_attr(key) & super::value::GONE != 0;
                            if key == "name" && !d.props.contains_key("name") && !gone {
                                return Ok(V::Str(c.name.clone()));
                            }
                            if key == "length" && !d.props.contains_key("length") && !gone {
                                let n = c.cls.ctor.as_ref().map_or(0, |f| f.length());
                                return Ok(V::Num(n as f64));
                            }
                        }
                        // A function's `length`: the parameters before the first with a default or the rest one.
                        Kind::Func(c) if (key == "length" || key == "name") && !d.props.contains_key(key) => {
                            if d.attrs.is_none() {
                                return Ok(if key == "length" {
                                    let n = c.func.length();
                                    V::Num(n as f64)
                                } else {
                                    V::Str(c.func.name.clone().unwrap_or_else(|| Str::from("")))
                                });
                            }
                            drop(d);
                            if let Some((Slot::Data(v), _)) = self.own_property(o, key)? {
                                return Ok(v);
                            }
                            return self.get_from_chain(o, hk, receiver);
                        }
                        Kind::Func(c) if key == "prototype" => {
                            if let Some(Slot::Data(v)) = d.props.get("prototype") {
                                return Ok(v.clone());
                            }
                            if c.func.arrow || c.func.method || d.stored_attr("prototype") & super::value::GONE != 0 {
                                drop(d);
                                return self.get_from_chain(o, hk, receiver);
                            }
                            drop(d);
                            let p = O::new(Kind::Plain, None);
                            p.set_own("constructor", target.clone());
                            p.hide("constructor");
                            o.set_own("prototype", V::Obj(p.clone()));
                            o.0.borrow_mut()
                                .set_attr("prototype", super::value::NO_ENUM | super::value::NO_CONFIG);
                            return Ok(V::Obj(p));
                        }
                        Kind::Bound(..) if (key == "name" || key == "length") && !d.props.contains_key(key) => {
                            drop(d);
                            if let Some((Slot::Data(v), _)) = self.own_property(o, key)? {
                                return Ok(v);
                            }
                            return self.get_from_chain(o, hk, receiver);
                        }
                        Kind::Prim(V::Str(s)) => {
                            let s = s.clone();
                            if key == "length" || key.parse::<usize>().is_ok() {
                                drop(d);
                                return self.get_str(&V::Str(s), key);
                            }
                        }
                        Kind::Native(n, _) => {
                            let n = *n;
                            if !d.props.contains_key(key) && (d.attrs.is_none() || d.stored_attr(key) == 0) {
                                drop(d);
                                if let Some(v) = self.native_static(n, key)? {
                                    return Ok(v);
                                }
                            }
                        }
                        Kind::Builtin(n @ ("Intl" | "console")) => {
                            let n = *n;
                            if !d.props.contains_key(key) && (d.attrs.is_none() || d.stored_attr(key) == 0) {
                                drop(d);
                                if let Some(v) = self.native_static(n, key)? {
                                    return Ok(v);
                                }
                            }
                        }
                        _ => {}
                    }
                }
                self.get_from_chain(o, hk, receiver)
            }
        }
    }

    /// `o[key]` read along the prototype chain, after what `get_from` answers for built-in kinds.
    #[inline]
    fn get_from_chain(&self, o: &O, key: &Hashed<'_>, receiver: &V) -> R<V> {
        let mut c = o.clone();
        loop {
            // One borrow per object on the chain; only what is found is cloned.
            let next = {
                let d = c.0.borrow();
                match d.props.get(key) {
                    Some(Slot::Data(v)) => return Ok(v.clone()),
                    Some(Slot::Accessor(a)) => {
                        let Some(g) = a.0.clone() else { return Ok(V::Undef) };
                        drop(d);
                        return self.call(&g, receiver.clone(), vec![]);
                    }
                    None => d.proto.clone(),
                }
            };
            match next {
                Some(p) => c = p,
                // The end of the chain: what every object, function or array inherits.
                None => return self.inherited(&c, key.text, receiver),
            }
        }
    }

    /// The function a method call uses, without making a bound copy for a built-in method: what `base[key]` reads,
    /// or the name of the built-in method it would read.
    #[inline]
    pub(crate) fn method<'k>(&self, base: &V, key: impl Into<Hashed<'k>>) -> R<Callee> {
        self.method_h(base, &key.into())
    }

    fn method_h(&self, base: &V, hk: &Hashed<'_>) -> R<Callee> {
        let key = hk.text;
        // What `get_from` answers before the prototype chain (lengths, items, a proxy's trap, a function's
        // `prototype`, a built-in's statics) is left to it.
        let special = key.as_bytes().first().is_some_and(u8::is_ascii_digit)
            || matches!(
                key,
                "length"
                    | "size"
                    | "prototype"
                    | "name"
                    | "source"
                    | "flags"
                    | "global"
                    | "lastIndex"
                    | "ignoreCase"
                    | "multiline"
                    | "dotAll"
                    | "unicode"
                    | "unicodeSets"
                    | "sticky"
                    | "hasIndices"
            );
        match base {
            V::Str(_) | V::Num(_) | V::Bool(_) if !special && self.prim_fast() => {
                Ok(super::builtins::method_for(base, key).map_or(Callee::Value(V::Undef), Callee::Native))
            }
            V::Obj(o) if !special && !matches!(o.0.borrow().kind, Kind::Proxy(..) | Kind::Native(..)) => {
                let mut cur = o.clone();
                loop {
                    // One borrow per object on the chain; only what is found is cloned.
                    let next = {
                        let d = cur.0.borrow();
                        match d.props.get(hk) {
                            Some(Slot::Data(v)) => return Ok(Callee::Value(v.clone())),
                            Some(Slot::Accessor(a)) => {
                                let Some(g) = a.0.clone() else {
                                    return Ok(Callee::Value(V::Undef));
                                };
                                drop(d);
                                return Ok(Callee::Value(self.call(&g, base.clone(), vec![])?));
                            }
                            None => d.proto.clone(),
                        }
                    };
                    match next {
                        Some(p) => cur = p,
                        // The end of the chain: what every object, function or array inherits.
                        None => return self.inherited_callee(&cur, key, base),
                    }
                }
            }
            _ => Ok(Callee::Value(self.get_from_h(base, hk, base)?)),
        }
    }

    /// `method` at a place in the code that keeps a cache of where it found the method last time.
    #[inline]
    pub(crate) fn method_cached<'k>(&self, base: &V, key: impl Into<Hashed<'k>>, cache: &PropCache) -> R<Callee> {
        if let V::Obj(o) = base {
            if let Some(v) = o.cached_get(cache) {
                return Ok(Callee::Value(v));
            }
            let hk = key.into();
            if let Some(v) = cache.get_and_fill(o, &hk) {
                return Ok(Callee::Value(v));
            }
            return self.method_h(base, &hk);
        }
        self.method_h(base, &key.into())
    }

    /// A Proxy's target and handler, when the value is one.
    pub fn proxy_parts(&self, v: &V) -> Option<(V, V)> {
        match v {
            V::Obj(o) => match &o.0.borrow().kind {
                Kind::Proxy(p) => Some((p.0.clone(), p.1.clone())),
                _ => None,
            },
            _ => None,
        }
    }

    /// `key in target`: a Proxy answers through its `has` trap, or with its target.
    pub fn has_prop<'k>(&self, target: &V, key: impl Into<Hashed<'k>>) -> R<bool> {
        let hk = key.into();
        let key = hk.text;
        let Some((t, h)) = self.proxy_parts(target) else {
            return Ok(self.has_h(target, &hk));
        };
        let trap = self.get_str(&h, "has")?;
        if trap.is_nullish() {
            return self.has_prop(&t, key);
        }
        Ok(self.call(&trap, h, vec![t, V::str(key)])?.truthy())
    }

    /// An own property's descriptor, or `undefined`: a Proxy answers through its `getOwnPropertyDescriptor` trap.
    pub fn proxy_own_descriptor(&self, target: &V, key: &str) -> R<Option<V>> {
        let Some((t, h)) = self.proxy_parts(target) else {
            return Ok(None);
        };
        let trap = self.get_str(&h, "getOwnPropertyDescriptor")?;
        if trap.is_nullish() {
            return Ok(Some(self.call_native(
                "Object.getOwnPropertyDescriptor",
                V::Undef,
                &[t, V::str(key)],
            )?));
        }
        Ok(Some(self.call(&trap, h, vec![t, V::str(key)])?))
    }

    #[inline]
    pub fn has<'k>(&self, target: &V, key: impl Into<Hashed<'k>>) -> bool {
        self.has_h(target, &key.into())
    }

    fn has_h(&self, target: &V, hk: &Hashed<'_>) -> bool {
        let key = hk.text;
        let V::Obj(o) = target else { return false };
        match &o.0.borrow().kind {
            Kind::Bytes(_) => {
                if let Some(found) = self.typed_has(o, key) {
                    return found;
                }
            }
            Kind::Array(items) => {
                if key == "length" {
                    return true;
                }
                if let Ok(i) = key.parse::<usize>() {
                    return i < items.len();
                }
            }
            Kind::Prim(V::Str(s))
                if key == "length" || key.parse::<usize>().is_ok_and(|i| i < s.encode_utf16().count()) =>
            {
                return true;
            }
            _ => {}
        }
        if matches!(key, "length" | "name") && matches!(o.0.borrow().kind, Kind::Func(_) | Kind::Class(_)) {
            return true;
        }
        let mut cur = o.clone();
        loop {
            let next = {
                let d = cur.0.borrow();
                if d.props.contains_key(hk) {
                    return true;
                }
                d.proto.clone()
            };
            match next {
                Some(p) => cur = p,
                None => return self.inherits(&cur, key),
            }
        }
    }

    pub fn set(&self, target: &V, key: &str, value: V) -> R<()> {
        self.set_with(target, &Hashed::from(key), None, value)
    }

    /// `set` with a key the caller already holds, so a new property keeps it instead of allocating another.
    pub fn set_rc(&self, target: &V, key: &Str, value: V) -> R<()> {
        self.set_with(target, &Hashed::from(key), Some(key), value)
    }

    fn set_with(&self, target: &V, hk: &Hashed<'_>, held: Option<&Str>, value: V) -> R<()> {
        let key = hk.text;
        let V::Obj(o) = target else {
            if target.is_nullish() {
                return self.type_error(format!(
                    "Cannot set properties of {} (setting '{key}')",
                    self.describe(target)
                ));
            }
            return self.type_error(format!(
                "Cannot create property '{key}' on {} {}",
                target.type_of(),
                self.describe(target)
            ));
        };
        {
            let mut d = o.0.borrow_mut();
            if matches!(d.kind, Kind::Bytes(_)) {
                drop(d);
                if self.typed_set(o, key, &value)?.is_some() {
                    return Ok(());
                }
                d = o.0.borrow_mut();
            }
            if d.frozen() {
                drop(d);
                return self.read_only(target, key);
            }
            if let Kind::Array(items) = &mut d.kind {
                if key == "length" {
                    let n = value.num();
                    if !(0.0..=super::builtins::MAX_ARRAY as f64).contains(&n) || n.fract() != 0.0 {
                        return Err(Ctl::Throw(self.error("RangeError", "Invalid array length")));
                    }
                    if n as usize > items.len() + SPARSE_GAP {
                        return self.unsupported("growing an array by more than a million empty slots");
                    }
                    if d.attrs.is_some() && d.stored_attr("length") & super::value::NO_WRITE != 0 {
                        drop(d);
                        return self.read_only(target, key);
                    }
                    let Kind::Array(items) = &mut d.kind else {
                        unreachable!()
                    };
                    self.charge((n as usize).saturating_sub(items.len()) * 16)?;
                    items.resize(n as usize, V::Undef);
                    if d.attrs.is_some() {
                        d.drop_item_accessors_from(n as usize);
                    }
                    return Ok(());
                }
                if let Ok(i) = key.parse::<usize>() {
                    if i > items.len() + SPARSE_GAP {
                        return self.unsupported("writing far past the end of an array (a sparse array)");
                    }
                    if i >= items.len() {
                        if d.closed() || (d.attrs.is_some() && d.stored_attr("length") & super::value::NO_WRITE != 0) {
                            drop(d);
                            return self.type_error(format!("Cannot add property {key}, object is not extensible"));
                        }
                        let Kind::Array(items) = &mut d.kind else {
                            unreachable!()
                        };
                        self.charge((i + 1 - items.len()) * 16)?;
                        items.resize(i + 1, V::Undef);
                    }
                    if d.attrs.is_some() && d.stored_attr(key) & super::value::ITEM_ACCESSOR != 0 {
                        let setter = match d.props.get(key) {
                            Some(Slot::Accessor(a)) => a.1.clone(),
                            _ => None,
                        };
                        drop(d);
                        return match setter {
                            Some(s) => self.call(&s, target.clone(), vec![value]).map(|_| ()),
                            None => self.type_error(format!(
                                "Cannot set property {key} of {} which has only a getter",
                                self.describe(target)
                            )),
                        };
                    }
                    if d.attrs.is_some() && d.stored_attr(key) & super::value::NO_WRITE != 0 {
                        drop(d);
                        return self.read_only(target, key);
                    }
                    let Kind::Array(items) = &mut d.kind else {
                        unreachable!()
                    };
                    items[i] = value;
                    return Ok(());
                }
            }
            match &d.kind {
                Kind::Proxy(p) => {
                    let (t, h) = (p.0.clone(), p.1.clone());
                    drop(d);
                    let trap = self.get_str(&h, "set")?;
                    if trap.is_nullish() {
                        return self.set_with(&t, hk, held, value);
                    }
                    let ok = self.call(&trap, h, vec![t, self.key_value(key), value, target.clone()])?;
                    if !ok.truthy() {
                        return self.type_error(format!("'set' on proxy: trap returned falsish for property '{key}'"));
                    }
                    return Ok(());
                }
                Kind::Func(_) if matches!(key, "length" | "name") && !d.props.contains_key(key) => {
                    drop(d);
                    return self.read_only(target, key);
                }
                Kind::Prim(V::Str(_)) if key == "length" || key.parse::<usize>().is_ok() => {
                    drop(d);
                    return self.read_only(target, key);
                }
                k => self.touch(k),
            }
            let read_only = d.attrs.is_some() && d.stored_attr(key) & super::value::NO_WRITE != 0;
            // `lastIndex` lives in the expression until `defineProperty` gives it attributes of its own; the flags
            // and `source` are accessors of `RegExp.prototype` with no setter.
            if matches!(d.kind, Kind::Regex(..)) && !d.props.contains_key(key) {
                if key == "lastIndex" {
                    if let Kind::Regex(rx) = &mut d.kind {
                        rx.last = super::value::LastIndex::new(value);
                    }
                    return Ok(());
                }
                if !self.patched.get() && super::regexp::member("", "", key).is_some() {
                    drop(d);
                    return self.type_error(format!(
                        "Cannot set property {key} of {} which has only a getter",
                        self.describe(target)
                    ));
                }
            }
            if let Some(slot @ Slot::Data(_)) = d.props.get_mut(hk) {
                if read_only {
                    drop(d);
                    return self.read_only(target, key);
                }
                *slot = Slot::Data(value);
                return Ok(());
            }
        }
        // A setter on the prototype chain.
        let mut cur = o.clone();
        loop {
            let next = {
                let d = cur.0.borrow();
                if let Some(Slot::Accessor(a)) = d.props.get(hk) {
                    let set = a.1.clone();
                    drop(d);
                    return match set {
                        Some(s) => self.call(&s, target.clone(), vec![value]).map(|_| ()),
                        None => self.type_error(format!(
                            "Cannot set property {key} of {} which has only a getter",
                            self.describe(target)
                        )),
                    };
                }
                match &d.proto {
                    Some(p) => p.clone(),
                    None => break,
                }
            };
            cur = next;
        }
        if let Some(set) = self.inherited_setter(&cur, key) {
            return match set {
                Some(s) => self.call(&s, target.clone(), vec![value]).map(|_| ()),
                None => self.type_error(format!(
                    "Cannot set property {key} of {} which has only a getter",
                    self.describe(target)
                )),
            };
        }
        // Not an own property (that was written above) and no setter: a new one.
        let key = match held {
            Some(k) => k.clone(),
            None => super::props::intern(key),
        };
        let mut d = o.0.borrow_mut();
        if d.closed() {
            drop(d);
            return self.type_error(format!("Cannot add property {key}, object is not extensible"));
        }
        if d.attrs.is_some() {
            // A property deleted from a built-in comes back as an ordinary one.
            d.set_attr(&key, 0);
        }
        d.props.push_new(key, Slot::Data(value));
        Ok(())
    }

    /// An assignment to a read-only property, which the language refuses.
    fn read_only<T>(&self, target: &V, key: &str) -> R<T> {
        self.type_error(format!(
            "Cannot assign to read only property '{key}' of {}",
            self.describe(target)
        ))
    }

    /// The items of an array read one by one, its accessor items through their getters.
    pub(crate) fn read_items(&self, o: &O) -> R<Vec<V>> {
        let len = match &o.0.borrow().kind {
            Kind::Array(items) => items.len(),
            _ => 0,
        };
        let a = V::Obj(o.clone());
        (0..len).map(|i| self.get(&a, &V::Num(i as f64))).collect()
    }

    /// The item at `at` of an array, through its getter when it is an accessor item; `None` past its end.
    #[inline]
    pub(crate) fn array_item(&self, o: &O, at: usize) -> R<Option<V>> {
        let d = o.0.borrow();
        let Kind::Array(items) = &d.kind else { return Ok(None) };
        if at >= items.len() {
            return Ok(None);
        }
        if d.attrs.is_some() && d.item_accessors() {
            drop(d);
            return self.get(&V::Obj(o.clone()), &V::Num(at as f64)).map(Some);
        }
        Ok(Some(items[at].clone()))
    }

    /// `a + b` when either is a string with a lone surrogate on: joined by code units, so two halves make a pair.
    #[cold]
    #[inline(never)]
    pub(crate) fn join_units(&self, a: &V, b: &V) -> R<V> {
        let units = |v: &V| -> R<Vec<u16>> {
            Ok(match super::value::wtf_of(v) {
                Some(u) => u.to_vec(),
                None => self.to_str(v)?.encode_utf16().collect(),
            })
        };
        let mut u = units(a)?;
        u.extend(units(b)?);
        self.string_size(u.len() * 2)?;
        Ok(V::from_units(&u))
    }

    /// Everything a `for...of`, a spread or `Array.from` walks.
    pub fn iterate(&self, v: &V) -> R<Vec<V>> {
        match v {
            V::Str(s) => Ok(s.chars().map(|c| V::Str(Str::from(c.to_string()))).collect()),
            V::Obj(o) => {
                let d = o.0.borrow();
                match &d.kind {
                    Kind::Wtf(u) => Ok(super::generator::code_points(u)),
                    Kind::Array(_) if d.item_accessors() => {
                        drop(d);
                        self.read_items(o)
                    }
                    Kind::Array(items) => Ok(items.clone()),
                    Kind::Set(items) => Ok(items.to_vec()),
                    Kind::Map(m) => Ok(m
                        .iter()
                        .map(|(k, v)| V::Obj(O::new(Kind::Array(vec![k.clone(), v.clone()]), None)))
                        .collect()),
                    _ => {
                        drop(d);
                        let mut iter = self.get_iter(v)?;
                        let mut out = Vec::new();
                        while let Some(x) = self.iter_step(&mut iter)? {
                            out.push(x);
                            if out.len() > 10_000_000 {
                                return self.unsupported("an endless iterator");
                            }
                        }
                        Ok(out)
                    }
                }
            }
            _ => self.type_error(format!("{} is not iterable", self.describe(v))),
        }
    }

    pub fn array(&self, items: Vec<V>) -> V {
        V::Obj(O::new(Kind::Array(items), None))
    }

    pub fn includes(items: &[V], v: &V) -> bool {
        items.iter().any(|x| same_value_zero(x, v))
    }

    pub fn new_data() -> Data {
        Data::bare_data(Kind::Plain, Default::default(), None)
    }
}

/// Arrays are stored densely: a write that would add more empty slots than this is refused instead of
/// allocating them.
const SPARSE_GAP: usize = 1 << 20;

/// What one render may build in strings and array slots, in bytes.
pub const RENDER_BUDGET: usize = 256 << 20;
/// The longest single string a render may build, in bytes.
pub const MAX_RENDER_STRING: usize = 32 << 20;
/// Nested calls, conversions and elements a render may go through.
pub const MAX_DEPTH: usize = 800;
/// Native stack a render may use, in bytes: well inside the 2 MB a spawned thread gets.
pub const STACK_BUDGET: usize = 1 << 20;

pub struct Depth<'a>(&'a Cell<usize>);
impl Drop for Depth<'_> {
    fn drop(&mut self) {
        self.0.set(self.0.get() - 1);
    }
}

/// `ToInt32`: the number cut to its integer, modulo 2^32. Beyond what an `i64` holds the remainder is taken first
/// (exact in floating point), where a plain cast would stop at the largest `i64`.
pub fn to_i32(n: f64) -> i32 {
    if !n.is_finite() {
        return 0;
    }
    let t = n.trunc();
    let t = if t.abs() < 9.0e18 { t } else { t % 4_294_967_296.0 };
    t as i64 as u32 as i32
}
pub fn to_u32(n: f64) -> u32 {
    to_i32(n) as u32
}

/// JavaScript compares strings by UTF-16 code units.
pub fn utf16_cmp(a: &str, b: &str) -> std::cmp::Ordering {
    a.encode_utf16().cmp(b.encode_utf16())
}

impl<'p> Interp<'p> {
    /// Forgets the long strings kept as UTF-16 for the next search in them: what a render searched in, kept for
    /// as long as the world rests, would hold its memory for nothing.
    pub(crate) fn forget_units(&self) {
        self.units.borrow_mut().clear();
        self.places.borrow_mut().clear();
    }

    /// The UTF-16 index of byte `byte` of `s`, as a number value has it.
    pub(super) fn unit_at(&self, s: &Str, byte: usize) -> f64 {
        self.places.borrow_mut().unit_at(s, byte) as f64
    }

    /// A string's UTF-16 units, kept for the few strings read last: the same string read again is not converted again.
    pub(crate) fn units_of(&self, s: &Str) -> Rc<[u16]> {
        const KEPT: usize = 4;
        // A short string converts faster than it is looked up.
        if s.len() < 64 {
            return s.encode_utf16().collect();
        }
        let mut kept = self.units.borrow_mut();
        if let Some(at) = kept.iter().position(|(k, _)| Str::ptr_eq(k, s)) {
            let hit = kept.remove(at);
            let units = hit.1.clone();
            kept.push(hit);
            return units;
        }
        let units: Rc<[u16]> = s.encode_utf16().collect();
        if kept.len() == KEPT {
            kept.remove(0);
        }
        kept.push((s.clone(), units.clone()));
        units
    }

    /// A string's `length`: its UTF-16 units, which an ASCII string has one per byte.
    pub(crate) fn utf16_len(&self, s: &Str) -> usize {
        if s.len() < 64 {
            // One unit for each character's first byte, and a second for a character of four bytes.
            return s
                .bytes()
                .map(|b| (b & 0xC0 != 0x80) as usize + (b >= 0xF0) as usize)
                .sum();
        }
        self.units_of(s).len()
    }

    /// A module's namespace object: one getter per export, read when it is used, as live bindings are.
    pub fn namespace(&self, id: &str) -> V {
        if let Some(v) = self.namespaces.borrow().get(id) {
            return v.clone();
        }
        let o = O::new(Kind::Plain, None);
        if let Some(Ok(exports)) = self.prog.module(id) {
            for name in exports.keys() {
                let getter = V::Obj(O::new(
                    Kind::Native("ns.export", Some(super::promise::ns_key(id, name))),
                    None,
                ));
                o.0.borrow_mut()
                    .props
                    .insert(Str::from(name.as_str()), super::promise::ns_slot(getter));
            }
        }
        o.set_own("@@Symbol.toStringTag", V::str("Module"));
        o.0.borrow_mut().set_frozen(true);
        let v = V::Obj(o);
        self.namespaces.borrow_mut().insert(id.to_string(), v.clone());
        v
    }

    pub fn namespace_export(&self, key: &V) -> R<V> {
        let k = self.to_str(key)?;
        let (module, name) = k.split_once('\u{0}').unwrap_or((&k, ""));
        let exports = match self.prog.module(module) {
            Some(Ok(exports)) => exports,
            Some(Err(message)) => return Err(Ctl::Throw(self.error("Error", &message))),
            None => return Ok(V::Undef),
        };
        let Some(e) = exports.get(name) else {
            return Ok(V::Undef);
        };
        let cx = Cx {
            scope: self.root.clone(),
            this: V::Undef,
            home: None,
            class: None,
        };
        self.eval(e, &cx)
    }
}

impl<'p> Interp<'p> {
    /// Runs a module's top level once: its classes (static blocks included) and variables are created and its
    /// statements run, in source order.
    /// Runs the top-level statements of the modules an entry imports, once each, as evaluating them would.
    pub fn boot(&self, entry: &str) -> R<()> {
        let Some(order) = self.prog.boot_of(entry) else {
            return Ok(());
        };
        let cx = Cx {
            scope: self.root.clone(),
            this: V::Undef,
            home: None,
            class: None,
        };
        for id in order {
            if !self.evaluated.borrow_mut().insert(id.to_string()) {
                continue;
            }
            let Some(list) = self.prog.effects(&id) else {
                continue;
            };
            self.booting.set(self.booting.get() + 1);
            let ran = list
                .map_err(|m| Ctl::Throw(self.error("Error", &m)))
                .and_then(|list| list.iter().try_for_each(|e| self.eval(e, &cx).map(drop)));
            // The statements are not kept (`Program::effects`): they are dropped here, having run.
            self.booting.set(self.booting.get() - 1);
            if ran.is_err() {
                // Half a module is not a module: the next render runs it again, from its start.
                self.evaluated.borrow_mut().remove(id.as_str());
            }
            ran?;
        }
        Ok(())
    }

    pub fn evaluate_module(&self, id: &str) -> R<()> {
        if !self.evaluated.borrow_mut().insert(id.to_string()) {
            return Ok(());
        }
        let Some(list) = self.prog.inits(id) else {
            return Ok(());
        };
        let list = list.map_err(|m| Ctl::Throw(self.error("Error", &m)))?;
        let cx = Cx {
            scope: self.root.clone(),
            this: V::Undef,
            home: None,
            class: None,
        };
        for e in &list {
            self.eval(e, &cx)?;
        }
        Ok(())
    }
}

/// Two words of state for `Math.random`, from the system's random keys; never both zero.
fn random_seed() -> [u64; 2] {
    use std::hash::{BuildHasher, Hasher};
    let word = || std::collections::hash_map::RandomState::new().build_hasher().finish();
    [word() | 1, word()]
}

/// Two words of state for `Math.random` read from the system now. A process made by `fork` holds its parent's random
/// keys, so the keys `random_seed` reads would give every process made from one parent the same numbers.
fn system_seed() -> [u64; 2] {
    let mut bytes = [0u8; 16];
    let read =
        std::fs::File::open("/dev/urandom").and_then(|mut file| std::io::Read::read_exact(&mut file, &mut bytes));
    if read.is_err() {
        // No device to read: the process's own id and the time make it differ from the parent's at least.
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos() as u64)
            .unwrap_or(0);
        bytes[..8].copy_from_slice(&(now ^ u64::from(std::process::id()).rotate_left(32)).to_le_bytes());
    }
    let [a, b] = random_seed();
    let word = |at: usize| u64::from_le_bytes(bytes[at..at + 8].try_into().unwrap_or([0; 8]));
    [(word(0) ^ a) | 1, word(8) ^ b]
}
