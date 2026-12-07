//! Components translated from TypeScript and React at build time (`compiler/src/translate.ts`), run in Rust.
//! No JavaScript engine is involved: the program is a tree of statements and expressions, and the
//! interpreter gives them JavaScript's meaning, as far as rendering code uses it.

mod builtins;
mod gc;
pub mod interp;
mod intl;
pub mod ir;
mod promise;
mod props;
mod regexp;
mod render;
mod resolve;
mod url;
pub mod value;

use std::cell::Cell;
use std::rc::Rc;

use interp::{Ctl, Interp};
use value::{Heap, V};

/// A translated program, loaded once and rendered many times.
pub struct Logic {
    program: ir::Program,
}

/// What a call needs besides its arguments: `process.env` and the clock.
pub struct Host {
    pub env: serde_json::Value,
    /// Milliseconds since 1970, what `Date.now()` returns during this render.
    pub now: f64,
}

impl Logic {
    /// Loads a program file, with the data files the build wrote beside it.
    /// A program built against a prelude is loaded with it, as one program.
    pub fn from_file(path: impl AsRef<std::path::Path>) -> Result<Logic, String> {
        Logic::from_program(Logic::read(path.as_ref(), 0)?)
    }

    fn read(path: &std::path::Path, depth: usize) -> Result<ir::Program, String> {
        let mut program = ir::Program::load(path)?;
        let dir = path.parent().unwrap_or(std::path::Path::new(".")).to_path_buf();
        if let Some(link) = program.link.take() {
            if depth >= 8 {
                return Err(format!("{}: preludes linked more than 8 deep", path.display()));
            }
            let prelude = Logic::read(&dir.join(link), depth + 1)?;
            // The program's own declarations come first; what it shares with the prelude (a library both reach
            // by the same path) is the same module, kept once.
            for (id, global) in prelude.globals {
                program.globals.entry(id).or_insert(global);
            }
            for (id, ns) in prelude.modules {
                program.modules.entry(id).or_insert(ns);
            }
            for (id, init) in prelude.inits {
                program.inits.entry(id).or_insert(init);
            }
            for (id, effects) in prelude.effects {
                program.effects.entry(id).or_insert(effects);
            }
            for (name, id) in prelude.entries {
                program.entries.entry(name.clone()).or_insert(id);
                if let Some(boot) = prelude.boot.get(&name) {
                    program.boot.entry(name).or_insert_with(|| boot.clone());
                }
            }
            program.problems.extend(prelude.problems);
            program.linked.extend(prelude.dir.map(|d| (d, prelude.files_dir)));
            program.linked.extend(prelude.linked);
        }
        program.dir = Some(dir);
        Ok(program)
    }

    /// Loads a program from its text. Data files are not found this way: use [`Logic::from_file`] for a program
    /// that has them.
    pub fn from_json(text: &str) -> Result<Logic, String> {
        Logic::from_program(serde_json::from_str(text).map_err(|e| format!("translated program: {e}"))?)
    }

    fn from_program(mut program: ir::Program) -> Result<Logic, String> {
        if program.version != 1 {
            return Err(format!(
                "translated program version {} is not supported",
                program.version
            ));
        }
        program.global_index = program
            .globals
            .keys()
            .enumerate()
            .map(|(i, id)| (id.clone(), i))
            .collect();
        resolve::program(&program);
        Ok(Logic { program })
    }

    pub fn entries(&self) -> impl Iterator<Item = &str> {
        self.program.entries.keys().map(String::as_str)
    }

    /// Calls an exported function with JSON arguments and writes what it returns as React would, in a world of
    /// its own that ends with the call.
    pub fn render(&self, entry: &str, args: &[serde_json::Value], host: &Host) -> Result<String, String> {
        let interp = Interp::new(&self.program, V::from_json(&host.env), host.now);
        call(&interp, entry, args)
    }

    /// A world that stays: modules are evaluated once and keep their state from one render to the next, as in a
    /// Node process, and what each render leaves behind is freed.
    pub fn world(&self, env: &serde_json::Value) -> World<'_> {
        let heap = Rc::new(Heap::default());
        let interp = {
            let _current = Heap::enter(&heap);
            Interp::new(&self.program, V::from_json(env), 0.0)
        };
        World {
            interp,
            heap,
            live: Cell::new(0),
        }
    }
}

/// A program kept running across renders. See [`Logic::world`].
pub struct World<'p> {
    interp: Interp<'p>,
    heap: Rc<Heap>,
    /// Objects and scopes alive after the last collection: the next one runs once the heap has doubled.
    live: Cell<usize>,
}

impl World<'_> {
    pub fn render(&self, entry: &str, args: &[serde_json::Value], now: f64) -> Result<String, String> {
        let result = {
            let _current = Heap::enter(&self.heap);
            self.interp.begin_render(now);
            let r = call(&self.interp, entry, args);
            self.interp.end_render();
            r
        };
        result
    }

    /// Frees what renders left behind once the heap has doubled since the last collection. A server calls it
    /// after it has answered, so no request waits for the collector.
    pub fn collect_if_grown(&self) {
        if self.heap.len() > 2 * self.live.get() + 20_000 {
            self.collect();
        }
    }

    /// Frees everything no longer reachable from the world. Returns how many objects and scopes went.
    pub fn collect(&self) -> usize {
        let freed = self.interp.collect(&self.heap);
        self.live.set(self.heap.len());
        freed
    }

    /// Objects and scopes the world currently tracks.
    pub fn heap_size(&self) -> usize {
        self.heap.len()
    }
}

fn call(interp: &Interp, entry: &str, args: &[serde_json::Value]) -> Result<String, String> {
    let id = interp
        .prog
        .entries
        .get(entry)
        .ok_or_else(|| format!("{entry} is not an entry of this program"))?;
    let run = || -> Result<String, Ctl> {
        interp.boot(entry)?;
        let f = interp.global(id)?;
        let args = args.iter().map(V::from_json).collect();
        let node = interp.call(&f, V::Undef, args)?;
        interp.run_jobs(None)?;
        let node = interp.await_value(node)?;
        // What the entry returns: an element is rendered, a string is the answer, anything else is written as JSON.
        match &node {
            V::Str(s) => Ok(s.to_string()),
            V::Obj(o) if !matches!(o.0.borrow().kind, value::Kind::Element) && !o.is_array() => interp.json_text(&node),
            _ => interp.render_to_string(&node),
        }
    };
    run().map_err(|e| match e {
        Ctl::Throw(v) => {
            let text = interp
                .to_str(&v)
                .map(|s| s.to_string())
                .unwrap_or_else(|_| "an error".into());
            if interp.is_unsupported(&v) {
                format!(
                    "not translatable yet: {}",
                    text.trim_start_matches("LyiteUnsupported: ")
                )
            } else {
                format!("uncaught {text}")
            }
        }
        Ctl::Ret(_) | Ctl::Brk(_) | Ctl::Cont(_) => "control flow escaped a function".into(),
    })
}
