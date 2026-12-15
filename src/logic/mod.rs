//! Components translated from TypeScript and React at build time (`compiler/src/translate.ts`), run in Rust.
//! No JavaScript engine is involved: the program is a tree of statements and expressions, and the
//! interpreter gives them JavaScript's meaning, as far as rendering code uses it.

mod bigint;
mod builtins;
mod collation;
mod collator;
mod collection;
mod compile;
mod grow;
pub(crate) use compile::whole_text;
mod date_format;
mod decode;
mod fetch;
mod fiber;
mod gc;
mod generator;
mod host;
mod icu_brk;
mod icu_data;
mod icu_dict;
mod icu_fallback_data;
mod icu_res;
pub mod image;
pub mod interp;
mod intl;
mod intl_data;
mod intl_date;
mod intl_date_data;
mod intl_interval;
mod intl_list_data;
mod intl_notation_data;
mod intl_number;
mod intl_number_data;
mod intl_numbering_data;
mod intl_plural_data;
mod intl_relative_data;
mod intl_tz;
mod intl_tz_data;
mod intl_unit;
mod intl_zone;
mod intl_zone_data;
mod intrinsics;
pub mod ir;
mod iter;
mod json_in;
pub mod jstr;
mod lazy;
mod list_format;
mod mapped;
mod normalize;
mod normalize_data;
mod number_format;
mod places;
mod plural_rules;
mod promise;
mod props;
mod regexp;
mod regexp_syntax;
pub mod registry;
mod relative_time;
pub mod render;
mod resolve;
pub mod sealed;
mod segmenter;
mod table;
mod typed;
mod url;
pub mod value;
pub(crate) mod vm;

use std::cell::Cell;
use std::rc::Rc;

use interp::{Ctl, Interp, Kept};
use value::{Heap, V};

/// How many native stacks generator bodies hold on this thread, running, stopped or kept for the next one.
pub fn fiber_stacks() -> usize {
    fiber::stacks()
}

/// Set in a process made from another one that shares its code: a call then keeps no spare scope in the code it
/// runs, since keeping one writes the shared memory the code is in.
pub static FROZEN: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

#[inline]
pub(crate) fn spare_take(c: &Cell<Option<sealed::Shared<value::Scope>>>) -> Option<sealed::Shared<value::Scope>> {
    if FROZEN.load(std::sync::atomic::Ordering::Relaxed) {
        None
    } else {
        c.take()
    }
}

#[inline]
pub(crate) fn spare_put(c: &Cell<Option<sealed::Shared<value::Scope>>>, s: sealed::Shared<value::Scope>) {
    if !FROZEN.load(std::sync::atomic::Ordering::Relaxed) {
        c.set(Some(s));
    }
}

/// A translated program, loaded once and rendered many times.
pub struct Logic {
    program: ir::Program,
    /// The program files loaded, the program first and its preludes after, each as its path was found.
    files: std::cell::RefCell<Vec<std::path::PathBuf>>,
}

/// A program file and the preludes it links, read up to one already loaded.
struct Chain {
    images: Vec<image::Image>,
    metas: Vec<image::Meta>,
    dirs: Vec<Option<(std::path::PathBuf, Option<String>)>>,
    files: Vec<std::path::PathBuf>,
    /// Whether the links reached a loaded file.
    reached: bool,
}

impl Chain {
    /// Reads `path` and the preludes it links, nearest first, stopping at one of `loaded`.
    fn read(path: &std::path::Path, loaded: &[std::path::PathBuf]) -> Result<Chain, String> {
        let same = |a: &std::path::Path| {
            let a = a.canonicalize().unwrap_or_else(|_| a.to_path_buf());
            loaded
                .iter()
                .any(|b| b.canonicalize().unwrap_or_else(|_| b.clone()) == a)
        };
        let mut chain = Chain {
            images: Vec::new(),
            metas: Vec::new(),
            dirs: Vec::new(),
            files: Vec::new(),
            reached: false,
        };
        let mut next = Some(path.to_path_buf());
        while let Some(path) = next.take() {
            if !loaded.is_empty() && same(&path) {
                chain.reached = true;
                break;
            }
            if chain.images.len() > 8 {
                return Err(format!("{}: preludes linked more than 8 deep", path.display()));
            }
            let image = image::Image::open(&path)?;
            let meta = image.meta().map_err(|e| format!("{}: {e}", path.display()))?;
            let dir = path.parent().unwrap_or(std::path::Path::new(".")).to_path_buf();
            next = meta.link.as_ref().map(|link| dir.join(link));
            chain.dirs.push(Some((dir, meta.files_dir.clone())));
            chain.images.push(image);
            chain.metas.push(meta);
            chain.files.push(path);
        }
        Ok(chain)
    }
}

/// A part's text with the source file of each function in it (`"src":[file,start,end]`) left out: a program numbers
/// the files it translated on its own, so the same part translated by two programs differs only there. The number
/// says where a function's text is, for `toString`, and the part's name says the file.
fn without_source_files(text: &[u8]) -> Vec<u8> {
    const KEY: &[u8] = b"\"src\":";
    let mut out = Vec::with_capacity(text.len());
    let mut i = 0;
    while i < text.len() {
        if text[i..].starts_with(KEY) {
            out.extend_from_slice(KEY);
            i += KEY.len();
            while text.get(i).is_some_and(u8::is_ascii_whitespace) {
                i += 1;
            }
            if text.get(i) == Some(&b'[') {
                out.push(b'[');
                i += 1;
                while text
                    .get(i)
                    .is_some_and(|b| b.is_ascii_digit() || b.is_ascii_whitespace())
                {
                    i += 1;
                }
            }
            continue;
        }
        out.push(text[i]);
        i += 1;
    }
    out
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
        let chain = Chain::read(path.as_ref(), &[])?;
        let program = ir::Program::new(chain.images, chain.metas, chain.dirs);
        // Indexing a program without a current index file reads its whole text: what that left free goes back.
        release_free_memory();
        let logic = Logic::from_program(program)?;
        *logic.files.borrow_mut() = chain.files;
        Ok(logic)
    }

    /// Adds a program file built against one this holds (its prelude, or a prelude of that): what was read and
    /// made of the loaded files is kept, and the new file and the preludes between it and them are added after.
    /// A world of this program grows with it ([`World::grow`]).
    ///
    /// Refused, with nothing changed, when the new file is not built against a loaded one, or declares a part a
    /// loaded file declares otherwise: a program standing in for its prelude's parts is loaded whole instead
    /// ([`Logic::from_file`]), since what the loaded files made is bound to their own. A part it declares as a loaded
    /// file does (a library file both translated) is the loaded one's.
    pub fn add(&self, path: impl AsRef<std::path::Path>) -> Result<(), String> {
        let path = path.as_ref();
        let loaded = self.files.borrow().clone();
        let chain = Chain::read(path, &loaded)?;
        if !chain.reached {
            return Err(format!("{}: not built against a loaded program", path.display()));
        }
        let version = chain.metas.first().map_or(0, |m| m.version);
        if version != self.program.version.get() {
            return Err(format!(
                "{}: translated program version {version} is not the loaded one",
                path.display()
            ));
        }
        let places = self.program.places();
        for image in &chain.images {
            for table in [
                image::Table::Globals,
                image::Table::Modules,
                image::Table::Inits,
                image::Table::Effects,
            ] {
                for i in 0..image.len(table) {
                    let name = image.name(table, i);
                    let Some(at) = places.find(table, name) else {
                        continue;
                    };
                    let (_, loaded, j) = places.at(table, at);
                    let text = |image: &image::Image, k: usize| {
                        let (at, len) = image.place(table, k);
                        image.source().text(at, len).map(|t| without_source_files(&t))
                    };
                    if text(loaded, j)? != text(image, i)? {
                        return Err(format!(
                            "{}: declares {name}, which a loaded program declares otherwise",
                            path.display()
                        ));
                    }
                }
            }
        }
        self.program.add(chain.images, chain.metas, chain.dirs);
        self.files.borrow_mut().splice(0..0, chain.files);
        release_free_memory();
        Ok(())
    }

    /// Reads every part of the program now rather than when first used: for a process that others are made from,
    /// so they share what was read instead of each reading it again. Returns how many parts were read.
    ///
    /// Every function is read to the end too (its scopes laid out, its code made), and what is read is sealed: kept
    /// for the life of the process, it is never counted, so running it writes none of the memory it is in.
    pub fn read_all(&self) -> usize {
        resolve::DEEP.with(|d| d.set(true));
        sealed::SEAL_NEW.with(|s| s.set(true));
        let mut n = self.program.read_all();
        loop {
            let seen = resolve::SEEN.with(|s| std::mem::take(&mut *s.borrow_mut()));
            if seen.is_empty() {
                break;
            }
            for f in seen {
                // SAFETY: a function of a declaration the program keeps; declarations never move (`grow.rs`).
                let f = unsafe { &*f };
                let _ = f.layout();
                if f.plan().is_none() && !f.no_vm.get() {
                    let _ = compile::Body::of_func(f);
                } else {
                    vm::prepare(f);
                }
                n += 1;
            }
        }
        resolve::DEEP.with(|d| d.set(false));
        sealed::SEAL_NEW.with(|s| s.set(false));
        n
    }

    /// Loads a program from its text. Data files are not found this way: use [`Logic::from_file`] for a program
    /// that has them.
    pub fn from_json(text: &str) -> Result<Logic, String> {
        let image = image::Image::of_text(text).map_err(|e| format!("translated program: {e}"))?;
        let meta = image.meta().map_err(|e| format!("translated program: {e}"))?;
        Logic::from_program(ir::Program::new(vec![image], vec![meta], vec![None]))
    }

    fn from_program(program: ir::Program) -> Result<Logic, String> {
        if program.version.get() != 1 {
            return Err(format!(
                "translated program version {} is not supported",
                program.version.get()
            ));
        }
        Ok(Logic {
            program,
            files: Default::default(),
        })
    }

    pub fn entries(&self) -> Vec<String> {
        self.program.entry_names()
    }

    /// Calls an exported function with JSON arguments and writes what it returns as React would, in a world of
    /// its own that ends with the call.
    pub fn render(&self, entry: &str, args: &[serde_json::Value], host: &Host) -> Result<String, String> {
        // A heap of its own, collected before it goes: what the render made in cycles is freed with it, so a
        // process that renders one call after another does not keep every one.
        let heap = Rc::new(Heap::default());
        let _current = Heap::enter(&heap);
        let interp = Interp::new(&self.program, env_object(&host.env), host.now);
        let answer = call(&interp, entry, args);
        interp.release_world();
        interp.collect(&heap);
        answer
    }

    /// A world that stays: modules are evaluated once and keep their state from one render to the next, as in a
    /// Node process, and what each render leaves behind is freed.
    pub fn world(&self, env: &serde_json::Value) -> World<'_> {
        let heap = Rc::new(Heap::default());
        let interp = {
            let _current = Heap::enter(&heap);
            Interp::new(&self.program, env_object(env), 0.0)
        };
        World {
            interp,
            heap,
            live: Cell::new(0),
            rendered: Cell::new(false),
            sealed: Cell::new(false),
            unreleased: Cell::new(0),
        }
    }
}

/// A program kept running across renders. See [`Logic::world`].
pub struct World<'p> {
    interp: Interp<'p>,
    heap: Rc<Heap>,
    /// Objects and scopes alive after the last collection: the next one runs once the heap has doubled.
    live: Cell<usize>,
    /// Whether a render has run, and whether what it left reachable has been sealed since ([`World::seal`]).
    rendered: Cell<bool>,
    sealed: Cell<bool>,
    /// What collections freed since the pages were last given back.
    unreleased: Cell<usize>,
}

impl Drop for World<'_> {
    fn drop(&mut self) {
        // What the world kept is let go and what is left in cycles collected while the world is still whole, so a
        // generator stopped in a cycle is unwound rather than left holding its stack.
        let _current = Heap::enter(&self.heap);
        self.interp.release_world();
        self.interp.collect(&self.heap);
    }
}

/// A value kept in a world by name, placed at `key` of argument `arg` when a render names it.
pub struct Place {
    pub arg: usize,
    pub key: String,
    pub name: String,
}

/// Why a render with kept values gave no answer.
pub enum Unrendered {
    /// A value it names is not kept: the host stores it again and retries.
    NotKept(String),
    Failed(String),
    /// The request body is not a render request.
    Rejected(String),
}

/// How much a heap grows past one and a half times before it is collected, so a world with almost nothing alive
/// is not collected after every render.
const MIN_GROWTH: usize = 1024;
/// What collections must free, in objects and scopes, before the pages they left are given back. Giving pages back
/// walks every free block, and the next renders touch the pages again: that costs more than a collection that
/// freed a few, and the memory it returns is a few megabytes at most then.
const RELEASE_AFTER: usize = 131_072;

/// The most renders one request takes: the first, and again while what it suspended on settled by its end (a
/// lazy module that loads another lazy module takes one pass more).
const SETTLE_PASSES: usize = 4;

/// Values a world keeps at once; keeping one more forgets the one kept first.
const MAX_KEPT: usize = 16;

impl World<'_> {
    pub fn render(&self, entry: &str, args: &[serde_json::Value], now: f64) -> Result<String, String> {
        self.render_with(entry, args, &[], now).map_err(|e| match e {
            Unrendered::NotKept(name) => format!("value not kept: {name}"),
            Unrendered::Failed(message) | Unrendered::Rejected(message) => message,
        })
    }

    /// Keeps `value` under `name`, made once into the world's own values, so later renders can be given it
    /// without the host sending and this world reading it again. A large value that rarely changes (a site's
    /// dictionary of translations, its configuration) is the use. Every render that names it gets the same
    /// object, as a module-level value would be: a program that changes it sees the change next time.
    pub fn keep(&self, name: &str, value: &serde_json::Value) {
        let _current = Heap::enter(&self.heap);
        let bytes = serde_json::to_vec(value).map_or(0, |text| text.len());
        self.store(name, V::from_json(value), bytes);
    }

    /// [`World::keep`] for a value given as JSON text, read straight into the world's values.
    pub fn keep_body(&self, name: &str, body: &[u8]) -> Result<(), String> {
        let _current = Heap::enter(&self.heap);
        let v = json_in::value_from_slice(body).map_err(|error| format!("body is not JSON: {error}"))?;
        self.store(name, v, body.len());
        Ok(())
    }

    /// Keeps at most `bytes` of JSON text in kept values ([`World::keep`]): keeping one more forgets those used
    /// longest ago until the rest fit. A forgotten value is answered as not kept, and the host stores it again. The
    /// values the latest render that named kept values asked for are forgotten only past [`MAX_KEPT`], so a render
    /// whose values together pass the limit still finds them all once they are stored again. A kept value takes about its text again in objects, and a site in many languages
    /// has a dictionary for each: without a limit a world holds up to [`MAX_KEPT`] of them.
    pub fn limit_kept(&self, bytes: usize) {
        self.interp.kept_limit.set(bytes);
    }

    fn store(&self, name: &str, value: V, bytes: usize) {
        let tick = self.interp.kept_tick.get();
        let named = self.interp.kept_named.borrow();
        let mut kept = self.interp.kept.borrow_mut();
        kept.retain(|k| k.name != name);
        kept.push(Kept {
            name: name.to_string(),
            value,
            bytes,
            used: Cell::new(tick),
        });
        let limit = self.interp.kept_limit.get();
        let mut total: usize = kept.iter().map(|k| k.bytes).sum();
        while kept.len() > MAX_KEPT || total > limit {
            // The one just stored stays. Of the others, the one used longest ago goes, sparing those the latest
            // render that named kept values asked for while there are others; past `MAX_KEPT` even those, so the
            // count always holds.
            let others = kept.len() - 1;
            let oldest = |spare: bool| {
                kept[..others]
                    .iter()
                    .enumerate()
                    .filter(|(_, k)| !spare || !named.contains(&k.name))
                    .min_by_key(|(_, k)| k.used.get())
                    .map(|(at, _)| at)
            };
            let Some(at) = oldest(true).or_else(|| (kept.len() > MAX_KEPT).then(|| oldest(false)).flatten()) else {
                break;
            };
            total -= kept.remove(at).bytes;
        }
    }

    /// Renders with kept values placed into the arguments first (see [`World::keep`]).
    pub fn render_with(
        &self,
        entry: &str,
        args: &[serde_json::Value],
        places: &[Place],
        now: f64,
    ) -> Result<String, Unrendered> {
        let _current = Heap::enter(&self.heap);
        self.render_settled(|| Ok((args.iter().map(V::from_json).collect(), places, now)), entry)
    }

    /// Renders a `POST /logic/<entry>` body (see [`json_in::request_from_slice`]), reading its arguments straight
    /// into the world's values. `now` is the clock to give when the body has none.
    pub fn render_body(&self, entry: &str, body: &[u8], now: impl FnOnce() -> f64) -> Result<String, Unrendered> {
        let _current = Heap::enter(&self.heap);
        let request = json_in::request_from_slice(body).map_err(Unrendered::Rejected)?;
        let now = request.now.unwrap_or_else(now);
        let places = request.places;
        let mut first = Some(request.args);
        self.render_settled(
            || {
                let args = match first.take() {
                    Some(args) => args,
                    None => json_in::request_from_slice(body).map_err(Unrendered::Rejected)?.args,
                };
                Ok((args, &places[..], now))
            },
            entry,
        )
    }

    /// Renders, and renders again while what the render suspended on has settled by its end, so the answer is
    /// the whole page and not a Suspense fallback: the first render after a start loads the `React.lazy`
    /// modules it meets, as a Node process that has served the page before has them loaded. Each pass reads the
    /// arguments afresh, as a new request would give them.
    fn render_settled<'a>(
        &self,
        mut request: impl FnMut() -> Result<(Vec<V>, &'a [Place], f64), Unrendered>,
        entry: &str,
    ) -> Result<String, Unrendered> {
        let mut pass = 0;
        self.interp.kept_tick.set(self.interp.kept_tick.get() + 1);
        loop {
            let (values, places, now) = request()?;
            let (r, settled) = self.render_values(entry, values, places, now);
            pass += 1;
            if !settled || pass >= SETTLE_PASSES || r.is_err() {
                return r;
            }
        }
    }

    /// Renders with arguments already made into values, which belong to this world's heap; the heap is current.
    /// Also answers whether a promise the render suspended on has settled since (see [`World::render_settled`]).
    fn render_values(
        &self,
        entry: &str,
        values: Vec<V>,
        places: &[Place],
        now: f64,
    ) -> (Result<String, Unrendered>, bool) {
        {
            let kept = self.interp.kept.borrow();
            let tick = self.interp.kept_tick.get();
            // What this render names is noted before one it misses is answered, so storing them again forgets
            // none of them for another.
            if !places.is_empty() {
                *self.interp.kept_named.borrow_mut() = places.iter().map(|place| place.name.clone()).collect();
            }
            let found: Vec<Option<&Kept>> = places
                .iter()
                .map(|place| kept.iter().find(|k| k.name == place.name))
                .collect();
            for k in found.iter().flatten() {
                k.used.set(tick);
            }
            for (place, k) in places.iter().zip(found) {
                let Some(Kept { value: v, .. }) = k else {
                    return (Err(Unrendered::NotKept(place.name.clone())), false);
                };
                match values.get(place.arg) {
                    Some(V::Obj(o)) if !o.is_array() => o.set_own(&place.key, v.clone()),
                    _ => {
                        let message = format!("argument {} is not an object to place {} in", place.arg, place.name);
                        return (Err(Unrendered::Failed(message)), false);
                    }
                }
            }
        }
        self.interp.begin_render(now);
        self.rendered.set(true);
        let r = call_values(&self.interp, entry, values);
        let settled = self.interp.react.suspension_settled();
        self.interp.end_render();
        (r.map_err(Unrendered::Failed), settled)
    }

    /// Frees what renders left behind once the heap has grown by half since the last collection. A server calls it
    /// after it has answered, so no request waits for the collector.
    ///
    /// The heap counts only what is alive: an object or scope reference counting frees leaves it at once. So it
    /// grows by what a render leaves in cycles, and half again is reached every few renders rather than after each.
    /// Half, not double: a renderer's resident memory follows its largest heap, and on the largest page measured
    /// growing to one and a half times took seven megabytes less than growing to double, for no measurable CPU.
    ///
    /// After the first render, which evaluates the modules a page needs, it collects and then seals what is left
    /// ([`World::seal`]).
    pub fn collect_if_grown(&self) {
        if self.rendered.get() && !self.sealed.replace(true) {
            self.collect();
            self.seal();
            release_free_memory();
            return;
        }
        if 2 * self.heap.len() > 3 * self.live.get() + 2 * MIN_GROWTH {
            let freed = self.collect();
            let owed = self.unreleased.get() + freed;
            if owed >= RELEASE_AFTER {
                self.unreleased.set(0);
                release_free_memory();
            } else {
                self.unreleased.set(owed);
            }
        }
    }

    /// Gives back what renders left behind, for a world with nothing to render for a while: collects what is left
    /// in cycles, however little the heap has grown, and returns the free pages to the system. Between two renders
    /// [`World::collect_if_grown`] lets the heap grow by half first, so that rendering does not pay for it every
    /// time; a world that has stopped would keep that for as long as it stays idle.
    pub fn rest(&self) {
        if self.heap.len() > self.live.get() {
            self.collect();
        }
        self.unreleased.set(0);
        self.interp.forget_units();
        self.forget_code();
        release_free_memory();
        release_unused_stack();
    }

    /// Lets go of the code read since the world last rested, to be read again if it is called again
    /// ([`ir::forget_read`]). Returns how many functions were let go.
    fn forget_code(&self) -> usize {
        // A render on the stack, of this world or another, or one stopped part way runs in code that has to stay.
        if Heap::entered() || fiber::unfinished() != 0 {
            return 0;
        }
        // SAFETY: every render enters its world's heap for as long as it runs, so none is below this call, and none is
        // stopped. A search runs no code of a program, so none is under way either.
        unsafe {
            regexp::forget_engines();
            ir::forget_read()
        }
    }

    /// Frees everything no longer reachable from the world. Returns how many objects and scopes went.
    pub fn collect(&self) -> usize {
        // What the collection frees gives its place in the heap back, so the heap is the current one.
        let _current = Heap::enter(&self.heap);
        let freed = self.interp.collect(&self.heap);
        self.live.set(self.heap.len());
        freed
    }

    /// Seals ([`sealed`]) what the world can reach: its module values, kept values and what they hold. Renders then
    /// take and let go of them without writing their memory; each is still freed when nothing holds it. Returns how
    /// many objects and scopes were sealed.
    pub fn seal(&self) -> usize {
        let _current = Heap::enter(&self.heap);
        self.interp.seal()
    }

    /// Makes room for the declarations of a program added since the world was made ([`Logic::add`]), gives
    /// `process.env` the values `env` has, in place of those it had, and draws `Math.random` afresh: the world is now
    /// another process's, and its numbers are its own.
    pub fn grow(&self, env: &serde_json::Value) {
        let _current = Heap::enter(&self.heap);
        let count = self.interp.prog.global_count();
        let mut globals = self.interp.globals.borrow_mut();
        if globals.len() < count {
            globals.resize(count, None);
        }
        drop(globals);
        self.interp.replace_env(env);
        self.interp.reseed_random();
    }

    /// Objects and scopes the world currently tracks.
    pub fn heap_size(&self) -> usize {
        self.heap.len()
    }
}

/// `process.env` as a program reads it: the host's values, or an empty object when the host gives none (`null`),
/// as in Node, where `process.env` is always an object. A world keeps that object for its life and a server fills
/// it with its own values ([`World::grow`]), so it has to be one from the start.
fn env_object(env: &serde_json::Value) -> V {
    if env.is_object() {
        V::from_json(env)
    } else {
        V::from_json(&serde_json::json!({}))
    }
}

/// Gives the pages a collection freed back to the system: the whole pages of the small-block region that only free
/// blocks cover, and those in the middle of the C heap. glibc returns only what is
/// free at the top of its heap on its own, so what a collection frees below a block still in use would stay
/// resident; other allocators return free pages themselves.
fn release_free_memory() {
    crate::alloc::release_free_pages();
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    {
        extern "C" {
            fn malloc_trim(pad: usize) -> i32;
        }
        // SAFETY: glibc's own call; it only releases pages its allocator holds free.
        unsafe {
            malloc_trim(0);
        }
    }
}

/// Gives the system back the pages of this thread's stack below where it is now. A render can go deep (a
/// large component tree, a long chain of calls) and every page it reached stays resident after, as much as the
/// whole stack, though nothing is on it any more; given back, a page is read as zeros the next time it is used.
fn release_unused_stack() {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    {
        #[repr(C, align(16))]
        struct Attr([u8; 128]);
        extern "C" {
            fn pthread_self() -> usize;
            fn pthread_getattr_np(thread: usize, attr: *mut Attr) -> i32;
            fn pthread_attr_getstack(attr: *const Attr, addr: *mut *mut u8, size: *mut usize) -> i32;
            fn pthread_attr_destroy(attr: *mut Attr) -> i32;
            fn madvise(addr: *mut u8, len: usize, advice: i32) -> i32;
        }
        const MADV_DONTNEED: i32 = 4;
        const PAGE: usize = 4096;
        // What this call and the ones it makes may still use below the current frame.
        const KEEP: usize = 64 * 1024;
        let marker = 0u8;
        let here = std::hint::black_box(&marker) as *const u8 as usize;
        let mut attr = Attr([0; 128]);
        let (mut low, mut size) = (std::ptr::null_mut::<u8>(), 0usize);
        // SAFETY: glibc's calls on this thread's own attributes; the range given back is this thread's stack, below
        // the frames in use, past the guard page.
        unsafe {
            if pthread_getattr_np(pthread_self(), &mut attr) != 0 {
                return;
            }
            let found = pthread_attr_getstack(&attr, &mut low, &mut size) == 0;
            pthread_attr_destroy(&mut attr);
            if !found || low.is_null() {
                return;
            }
            let start = (low as usize + PAGE).next_multiple_of(PAGE);
            let end = here.saturating_sub(KEEP) / PAGE * PAGE;
            if end > start && here < low as usize + size {
                madvise(start as *mut u8, end - start, MADV_DONTNEED);
            }
        }
    }
}

fn call(interp: &Interp, entry: &str, args: &[serde_json::Value]) -> Result<String, String> {
    call_values(interp, entry, args.iter().map(V::from_json).collect())
}

fn call_values(interp: &Interp, entry: &str, args: Vec<V>) -> Result<String, String> {
    // Generators the last render dropped part way are unwound before this one starts.
    interp.unwind_abandoned();
    let id = interp
        .prog
        .entry(entry)
        .ok_or_else(|| format!("{entry} is not an entry of this program"))?;
    let id = &id;
    let run = || -> Result<String, Ctl> {
        interp.boot(entry)?;
        let f = interp.global(id)?;
        let node = interp.call(&f, V::Undef, args)?;
        interp.run_jobs(None)?;
        let node = interp.await_value(node)?;
        // What the entry returns: an element (or a number, a BigInt, an array) is rendered, a string is the answer, any
        // other object is written as JSON.
        match &node {
            V::Str(s) => Ok(s.to_string()),
            V::Obj(o)
                if !matches!(
                    o.0.borrow().kind,
                    value::Kind::Element | value::Kind::BigInt(_) | value::Kind::Wtf(_)
                ) && !o.is_array() =>
            {
                interp.json_text(&node)
            }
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
        Ctl::Ret(_) | Ctl::Brk(_) | Ctl::Cont(_) | Ctl::Abandon => "control flow escaped a function".into(),
    })
}

/// While it lives, what is read of a program is sealed as it is made ([`sealed::SEAL_NEW`]): for a process that keeps
/// what it reads for its whole life and shares it with the processes made from it.
pub struct KeepRead(bool);

impl KeepRead {
    pub fn start() -> KeepRead {
        KeepRead(sealed::SEAL_NEW.with(|s| s.replace(true)))
    }
}

impl Drop for KeepRead {
    fn drop(&mut self) {
        sealed::SEAL_NEW.with(|s| s.set(self.0));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `tests/fixtures/rested/page.ts` as the compiler translates it: closures, a class and a generator made while the
    /// program loads, and data a function returns by identity.
    #[test]
    fn code_let_go_at_rest_is_read_again_and_then_stays() {
        let dir = std::env::temp_dir().join(format!("lyite-rested-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("program.json");
        std::fs::write(&path, include_str!("../../tests/fixtures/rested/program.json")).unwrap();
        let logic = Logic::from_file(&path).unwrap();
        let world = logic.world(&serde_json::json!({}));
        let page = |n: usize| {
            let out = world.render("page", &["t".into()], 0.0).unwrap();
            assert_eq!(out, format!("t|{n}|14|8|{}|p0,p1,p2|true|3|2", n + 1));
        };
        page(1);
        let first = world.forget_code();
        assert!(first > 5, "{first} functions let go");
        // Nothing has been read since, so there is nothing to let go of.
        assert_eq!(world.forget_code(), 0);
        page(2);
        page(3);
        // What was called again stays; a function written in another is read anew with it, so it goes once more.
        let second = world.forget_code();
        assert!(second < first, "{second} functions let go again");
        page(4);
        assert_eq!(world.forget_code(), 0);
        world.rest();
        page(5);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn no_code_is_let_go_while_a_world_works() {
        let logic = Logic::from_json(include_str!("../../tests/fixtures/rested/program.json")).unwrap();
        let world = logic.world(&serde_json::json!({}));
        world.render("page", &["t".into()], 0.0).unwrap();
        let _current = Heap::enter(&world.heap);
        assert_eq!(world.forget_code(), 0);
    }
}
