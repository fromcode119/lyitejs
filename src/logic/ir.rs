//! The translated program, as the compiler writes it (`compiler/src/translate.ts`): every function, class
//! and module value the entry components reach, as trees of expressions and statements.

use super::sealed::Shared;
use crate::logic::jstr::Str;
use indexmap::IndexMap;
use serde::Deserialize;
use std::cell::{OnceCell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

use super::decode;
use super::grow::Grow;
use super::image::{Image, Meta, Places, Table};
use super::lazy::{Context, Part, Text};
use super::value::{Layout, Resolved, V};

/// The layout of a scope, filled in by the loader (`resolve.rs`); empty means no scope is made there.
pub type Lay = OnceCell<Shared<Layout>>;

pub struct Program {
    pub version: std::cell::Cell<u32>,
    /// The entries a render can call: the program's own, then those of its preludes it does not have.
    entries: RefCell<HashMap<String, String>>,
    /// Where each declaration, module namespace, `inits` and `effects` list is, in the program file and the
    /// preludes it is built against (`image.rs`); a global's place among them is its place among the interpreter's
    /// module values.
    places: RefCell<Rc<Places>>,
    /// Each declaration, read and laid out (`resolve.rs`) the first time it is used, by its place.
    decls: Grow<Ready<Box<Parsed<Global>>>>,
    /// Module namespaces (`import * as m`, `import()`), by place: each export and the value it stands for.
    modules: Grow<Ready<Parsed<Exports>>>,
    pub problems: RefCell<Vec<String>>,
    /// For each entry, the modules whose `effects` run before its first call, in evaluation order.
    boot: RefCell<HashMap<String, Vec<String>>>,
    /// Where the build shipped the files the program's modules read beside themselves
    /// (`readFileSync(new URL("./x.json", import.meta.url))`), relative to the program file.
    files_dir: RefCell<Option<String>>,
    /// The directory of the program file, where data written beside it ([`Lit::file`]) is read from.
    dir: RefCell<Option<std::path::PathBuf>>,
    /// The directories and shipped files of the preludes loaded with this program, nearest first: what this
    /// program's own directory does not hold is read from them.
    linked: RefCell<Vec<(std::path::PathBuf, Option<String>)>>,
    /// The sources of this program and of each prelude loaded with it, by [`Src::set`] (its place in `places`):
    /// where their files are read from, and each text once it has been read.
    source_sets: Grow<SourceSet>,
}

/// A module's text, as the program holds it.
#[derive(Deserialize)]
#[serde(untagged)]
pub enum SourceText {
    Text(Str),
    File { file: String },
}

/// The module texts of one program file: read from it the first time a text is asked for.
struct SourceSet {
    dir: Option<std::path::PathBuf>,
    texts: OnceCell<Vec<SourceText>>,
    /// The texts asked for of modules kept in files, by module and place. Only these are held: a module is often a
    /// megabyte, read for one function whose text a library looks at.
    read: RefCell<HashMap<(u32, u32, u32), Str>>,
}

/// The bytes from `start` to `end` of a file, as text; `None` when the file does not have them.
fn file_text(path: &std::path::Path, start: u32, end: u32) -> Option<Str> {
    use std::io::{Read as _, Seek as _, SeekFrom};
    let mut file = std::fs::File::open(path).ok()?;
    if u64::from(end) > file.metadata().ok()?.len() {
        return None;
    }
    let mut text = vec![0; end.checked_sub(start)? as usize];
    file.seek(SeekFrom::Start(start.into())).ok()?;
    file.read_exact(&mut text).ok()?;
    String::from_utf8(text).ok().map(Str::from)
}

/// Where a function's or class's text is: the program file it came from (its place in [`Places`], the deepest
/// prelude first and the program last), its module there, and the UTF-8 byte range in that module's text.
#[derive(Clone, Copy)]
pub struct Src {
    pub set: u16,
    pub file: u32,
    pub start: u32,
    pub end: u32,
}

thread_local! {
    /// The program file whose declarations are being read, for [`Src::set`].
    static SOURCE_SET: std::cell::Cell<u16> = const { std::cell::Cell::new(0) };
}

/// The program file whose declarations are being read now.
pub(super) fn source_set() -> u16 {
    SOURCE_SET.with(|s| s.get())
}

/// Runs `f` reading the declarations of program file `set`: a part read later, when first used, is still of the file
/// it came from.
pub(super) fn in_set<T>(set: u16, f: impl FnOnce() -> T) -> T {
    let outer = SOURCE_SET.with(|s| s.replace(set));
    let r = f();
    SOURCE_SET.with(|s| s.set(outer));
    r
}

fn src<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<Src>, D::Error> {
    let r = <Option<[u32; 3]>>::deserialize(d)?;
    Ok(r.map(|[file, start, end]| Src {
        set: SOURCE_SET.with(|s| s.get()),
        file,
        start,
        end,
    }))
}

impl Program {
    /// The text of a function or class, as it was written; `None` when the program does not carry it.
    pub fn source_text(&self, src: Src) -> Option<Str> {
        let set = self.source_sets.get(src.set as usize)?;
        let places = self.places();
        let texts = set.texts.get_or_init(|| {
            let image = &places.images()[src.set as usize];
            let sources = image.meta().ok().and_then(|m| m.sources);
            sources
                .and_then(|(at, len)| image.source().parse(at, len as usize).ok())
                .unwrap_or_default()
        });
        match texts.get(src.file as usize)? {
            SourceText::Text(t) => t.get(src.start as usize..src.end as usize).map(Str::from),
            SourceText::File { file } => {
                let place = (src.file, src.start, src.end);
                if let Some(t) = set.read.borrow().get(&place) {
                    return Some(t.clone());
                }
                let t = file_text(&set.dir.as_ref()?.join(file), src.start, src.end)?;
                set.read.borrow_mut().insert(place, t.clone());
                Some(t)
            }
        }
    }
}

/// A part of the program, read the first time it is used.
type Ready<T> = OnceCell<T>;
/// What reading a part gave: the part, or why it could not be read.
type Parsed<T> = Result<T, String>;
/// A module namespace's exports, each with the value it stands for.
pub type Exports = IndexMap<String, E>;

/// A part of the program read the first time it is used.
fn cells<T>(n: usize) -> impl Iterator<Item = OnceCell<T>> {
    (0..n).map(|_| OnceCell::new())
}

impl Program {
    /// A program and the preludes it is built against, nearest first, with what was read of each besides its
    /// tables. The program's own entries come first; a prelude's are added where the program has none.
    pub fn new(
        images: Vec<Image>,
        metas: Vec<Meta>,
        dirs: Vec<Option<(std::path::PathBuf, Option<String>)>>,
    ) -> Program {
        let program = Program {
            version: std::cell::Cell::new(0),
            entries: RefCell::default(),
            places: RefCell::new(Rc::new(Places::new(Vec::new()))),
            decls: Grow::new(cells(0)),
            modules: Grow::new(cells(0)),
            problems: RefCell::default(),
            boot: RefCell::default(),
            files_dir: RefCell::default(),
            dir: RefCell::default(),
            source_sets: Grow::new([]),
            linked: RefCell::default(),
        };
        program.add(images, metas, dirs);
        program
    }

    /// Adds a program built against what this one holds: `images` are its file and the preludes it links that are
    /// not loaded yet, nearest first. What was read of this one stays as it is, at the places it has: the new
    /// files' declarations are laid out after it, the deepest first and the program last, so a prelude's
    /// declarations have the same places whatever program is built against it. The new program's own entries come
    /// first; this one's stay where the new one has none.
    pub fn add(&self, images: Vec<Image>, metas: Vec<Meta>, dirs: Vec<Option<(std::path::PathBuf, Option<String>)>>) {
        let mut images = images;
        images.reverse();
        let places = Rc::new(self.places().with(images));
        self.decls
            .extend(cells(places.count(Table::Globals) - self.decls.len()));
        self.modules
            .extend(cells(places.count(Table::Modules) - self.modules.len()));
        self.source_sets.extend(dirs.iter().rev().map(|d| SourceSet {
            dir: d.as_ref().map(|(dir, _)| dir.clone()),
            texts: OnceCell::new(),
            read: RefCell::new(HashMap::new()),
        }));
        *self.places.borrow_mut() = places;
        let mut metas = metas.into_iter();
        let own = metas.next().unwrap_or_default();
        if self.version.get() == 0 {
            self.version.set(own.version);
        }
        let (mut entries, mut boot) = (own.entries, own.boot);
        let mut problems = own.problems;
        for prelude in metas {
            for (name, id) in prelude.entries {
                entries.entry(name.clone()).or_insert(id);
                if let Some(b) = prelude.boot.get(&name) {
                    boot.entry(name).or_insert_with(|| b.clone());
                }
            }
            problems.extend(prelude.problems);
        }
        // What this program held is now a prelude of the new one: its entries stay where the new one has none.
        for (name, id) in self.entries.take() {
            if let Some(b) = self.boot.borrow_mut().remove(&name) {
                boot.entry(name.clone()).or_insert(b);
            }
            entries.entry(name).or_insert(id);
        }
        *self.entries.borrow_mut() = entries;
        *self.boot.borrow_mut() = boot;
        self.problems.borrow_mut().extend(problems);
        let mut linked: Vec<_> = dirs.iter().skip(1).flatten().cloned().collect();
        if let Some(own) = self.dir.borrow().clone() {
            linked.push((own, self.files_dir.borrow().clone()));
        }
        linked.extend(self.linked.take());
        *self.linked.borrow_mut() = linked;
        *self.files_dir.borrow_mut() = own.files_dir;
        *self.dir.borrow_mut() = dirs.first().cloned().flatten().map(|(d, _)| d);
    }

    /// Where each declaration and module is: a snapshot, as the program may be extended ([`Program::add`]).
    pub fn places(&self) -> Rc<Places> {
        self.places.borrow().clone()
    }

    /// Reads and lays out every declaration and module namespace not read yet, so that what is made of them is in
    /// place before the program is shared ([`super::Logic::read_all`]). Returns how many were read.
    pub fn read_all(&self) -> usize {
        let places = self.places();
        let mut read = 0;
        for i in 0..self.decls.len() {
            if self.decls[i].get().is_none() {
                let _ = self.decl(i);
                read += 1;
            }
        }
        for i in 0..self.modules.len() {
            let (_, image, j) = places.at(Table::Modules, i);
            let name = image.name(Table::Modules, j).to_string();
            if self.modules[i].get().is_none() {
                let _ = self.module(&name);
                read += 1;
            }
        }
        read
    }

    /// The names of the entries a render can call.
    pub fn entry_names(&self) -> Vec<String> {
        self.entries.borrow().keys().cloned().collect()
    }

    /// The global an entry calls.
    pub fn entry(&self, name: &str) -> Option<String> {
        self.entries.borrow().get(name).cloned()
    }

    /// The modules whose `effects` run before entry `name` is first called, in evaluation order.
    pub fn boot_of(&self, name: &str) -> Option<Vec<String>> {
        self.boot.borrow().get(name).cloned()
    }

    /// How many module values the program has places for.
    pub fn global_count(&self) -> usize {
        self.places().count(Table::Globals)
    }

    /// A global's place among the module values.
    pub fn global_place(&self, id: &str) -> Option<usize> {
        self.places().global(id)
    }

    /// The declaration of a global, read and laid out the first time it is asked for.
    pub fn global(&self, id: &str) -> Option<Result<&Global, String>> {
        let i = self.global_place(id)?;
        Some(self.decl(i))
    }

    fn decl(&self, i: usize) -> Result<&Global, String> {
        self.decls[i]
            .get_or_init(|| {
                Box::new((|| {
                    let places = self.places();
                    let (set, image, j) = places.at(Table::Globals, i);
                    let (at, len) = image.place(Table::Globals, j);
                    let global: Global = in_set(set, || image.source().parse(at, len))
                        .map_err(|e| format!("a declaration of the program: {e}"))?;
                    super::resolve::global(self, &global);
                    Ok(global)
                })())
            })
            .as_ref()
            .as_ref()
            .map_err(Clone::clone)
    }

    /// The initialiser of global `id`, read from the program again and laid out: what a world runs when another
    /// world of the program has already run the one read with the declaration, and let it go.
    pub fn initialiser(&self, id: &str) -> Result<Option<E>, String> {
        let Some(i) = self.global_place(id) else {
            return Ok(None);
        };
        let places = self.places();
        let (set, image, j) = places.at(Table::Globals, i);
        let (at, len) = image.place(Table::Globals, j);
        let global: Global =
            in_set(set, || image.source().parse(at, len)).map_err(|e| format!("a declaration of the program: {e}"))?;
        super::resolve::global(self, &global);
        Ok(global.init.into_inner())
    }

    /// A module's namespace: each export and the value it stands for, read and laid out the first time it is used.
    pub fn module(&self, id: &str) -> Option<Result<&IndexMap<String, E>, String>> {
        let i = self.places().find(Table::Modules, id)?;
        let ready = self.modules[i].get_or_init(|| {
            let places = self.places();
            let (set, image, j) = places.at(Table::Modules, i);
            let (at, len) = image.place(Table::Modules, j);
            let exports: IndexMap<String, E> =
                in_set(set, || image.source().parse(at, len)).map_err(|e| format!("a module of the program: {e}"))?;
            for e in exports.values() {
                super::resolve::exprs(self, std::slice::from_ref(e));
            }
            Ok(exports)
        });
        Some(ready.as_ref().map_err(Clone::clone))
    }

    /// What evaluating module `id` runs, the first time `import()` loads it. Read from the program each time it is
    /// asked for and not kept: a world runs it once, and the statements are then of no more use to it.
    pub fn inits(&self, id: &str) -> Option<Result<Vec<E>, String>> {
        self.exprs(Table::Inits, id)
    }

    /// The top-level statements of module `id`, run once before an entry that imports it is called; read each time
    /// and not kept, as [`Program::inits`].
    pub fn effects(&self, id: &str) -> Option<Result<Vec<E>, String>> {
        self.exprs(Table::Effects, id)
    }

    fn exprs(&self, table: Table, id: &str) -> Option<Result<Vec<E>, String>> {
        let i = self.places().find(table, id)?;
        let places = self.places();
        let (set, image, j) = places.at(table, i);
        let (at, len) = image.place(table, j);
        let _code = crate::alloc::for_code();
        let list: Result<Vec<E>, String> =
            in_set(set, || image.source().parse(at, len)).map_err(|e| format!("a module of the program: {e}"));
        if let Ok(list) = &list {
            super::resolve::exprs(self, list);
        }
        Some(list)
    }

    /// Reads a file a module shipped beside itself, by its path from the program's root. Nothing outside the
    /// shipped files can be named: no absolute path, no `..`.
    pub fn read_file(&self, path: &str) -> Result<String, String> {
        let own = self
            .dir
            .borrow()
            .clone()
            .map(|dir| (dir, self.files_dir.borrow().clone()));
        let linked = self.linked.borrow();
        let mut last = Err(format!("{path}: this program ships no files"));
        for (dir, files) in own.iter().chain(linked.iter()) {
            if let Some(files) = files {
                last = Program::read_shipped(dir, files, path);
                if last.is_ok() {
                    break;
                }
            }
        }
        last
    }

    fn read_shipped(dir: &std::path::Path, files: &str, path: &str) -> Result<String, String> {
        let refused = || format!("{path}: not a file the program ships");
        let parts: Vec<&str> = path.split('/').filter(|p| !p.is_empty() && *p != ".").collect();
        // Each part must be one plain name: no `..`, no drive or other prefix, no separator of another system.
        let plain = |p: &&str| {
            !p.contains(['\\', ':', '\0'])
                && matches!(
                    std::path::Path::new(p).components().collect::<Vec<_>>()[..],
                    [std::path::Component::Normal(_)]
                )
        };
        if parts.is_empty() || !parts.iter().all(plain) {
            return Err(refused());
        }
        let base = dir.join(files).canonicalize().map_err(|_| refused())?;
        let full = parts
            .iter()
            .fold(base.clone(), |d, p| d.join(p))
            .canonicalize()
            .map_err(|_| refused())?;
        // A link inside the shipped files that points outside them is not followed.
        if !full.starts_with(&base) {
            return Err(refused());
        }
        std::fs::read_to_string(&full).map_err(|_| refused())
    }

    /// Reads a data file written beside the program.
    /// A prelude's data is read from the prelude's directory.
    pub fn read_data(&self, file: &str) -> Result<String, String> {
        let dir = self.dir.borrow().clone();
        let dir = dir
            .as_ref()
            .ok_or_else(|| format!("data file {file}: a program with data files is loaded from its file"))?;
        let path = dir.join(file);
        let first = std::fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()));
        if first.is_ok() {
            return first;
        }
        for (dir, _) in self.linked.borrow().iter() {
            if let Ok(text) = std::fs::read_to_string(dir.join(file)) {
                return Ok(text);
            }
        }
        first
    }
}

#[derive(Deserialize)]
pub struct Global {
    /// The initialiser, until it has run: a module value is made once per world, so its expression is not kept
    /// after that. Another world of the same program reads it from the program again ([`Program::initialiser`]).
    #[serde(default, deserialize_with = "initialiser")]
    pub init: RefCell<Option<E>>,
    /// Whether `init` was there and has run.
    #[serde(skip)]
    pub ran: std::cell::Cell<bool>,
    #[serde(rename = "fn")]
    pub func: Option<Shared<Func>>,
    pub cls: Option<Rc<Cls>>,
    /// A module-level `var`: read while its own initialiser runs (`var E = f(E || {})`), it is `undefined`, as a
    /// hoisted `var` is, where a `let` or `const` is not initialised yet.
    #[serde(default, rename = "var")]
    pub is_var: bool,
}

/// A function of the program. Most are never called, so until one is it holds only where its parameters and body are;
/// what is read of it, and made of that, is in one place of its own ([`Read`]).
#[derive(Deserialize)]
#[serde(try_from = "FuncText")]
pub struct Func {
    read: OnceCell<Box<Read>>,
    /// Where the parameters and the body are in the program file; `None` for a program not read from one, whose
    /// functions are read with it.
    text: Option<Text>,
    /// The scopes around the function, for when it is laid out.
    context: std::cell::Cell<Option<Rc<Context>>>,
    /// The function's `name`: its own, or the one of the variable or key it is assigned to where it is written.
    pub name: Option<Str>,
    /// Where its text is, for `Function.prototype.toString`.
    pub src: Option<Src>,
    pub arrow: bool,
    pub is_async: bool,
    pub gen: bool,
    /// Whether the function reads `arguments`, so the list is made only for one that does.
    pub args: bool,
    /// A method or accessor (`{ m() {} }`, a class's `get x()`): no constructor, so it has no `prototype`.
    pub method: bool,
    /// Whether what was read of the function has been let go once ([`forget_read`]).
    forgotten: std::cell::Cell<bool>,
    /// A class's constructor, which runs only as the tree walk and the compiled closures run it.
    pub(crate) no_vm: std::cell::Cell<bool>,
}

/// What is read of a function when it is first needed, and what is made of it.
pub(crate) struct Read {
    /// The body made ready to run, the first time the function is called. Declared first, with the plan, so they are
    /// dropped before the nodes they point into.
    pub compiled: OnceCell<Box<super::compile::Body>>,
    /// How the register machine runs it, when it does (see `vm`): worked out when the function is laid out.
    pub vm: OnceCell<Box<super::vm::Plan>>,
    pub layout: Lay,
    laid_out: std::cell::Cell<bool>,
    pub params: Box<[Param]>,
    pub body: Box<[S]>,
}

impl Read {
    fn new(params: Box<[Param]>, body: Box<[S]>) -> Box<Read> {
        Box::new(Read {
            compiled: OnceCell::new(),
            vm: OnceCell::new(),
            layout: Lay::new(),
            laid_out: std::cell::Cell::new(false),
            params,
            body,
        })
    }
}

/// A function as the program file writes it.
#[derive(Deserialize)]
struct FuncText {
    #[serde(default, deserialize_with = "src")]
    src: Option<Src>,
    params: Part<Box<[Param]>>,
    body: Part<Box<[S]>>,
    #[serde(default)]
    arrow: bool,
    #[serde(default, rename = "async")]
    is_async: bool,
    #[serde(default)]
    gen: bool,
    #[serde(default)]
    args: bool,
    #[serde(default)]
    name: Option<Str>,
    #[serde(default)]
    method: bool,
}

impl TryFrom<FuncText> for Func {
    type Error = &'static str;

    fn try_from(f: FuncText) -> Result<Func, &'static str> {
        let (text, read) = match (f.params, f.body) {
            (
                Part::Place { at, len },
                Part::Place {
                    at: body,
                    len: body_len,
                },
            ) => (Some(Text::new((at, len), (body, body_len))?), OnceCell::new()),
            (Part::Written(params), Part::Written(body)) => (None, OnceCell::from(Read::new(params, body))),
            _ => return Err("a function written in part as a place"),
        };
        Ok(Func {
            read,
            text,
            context: std::cell::Cell::new(None),
            name: f.name,
            src: f.src,
            arrow: f.arrow,
            is_async: f.is_async,
            gen: f.gen,
            args: f.args,
            method: f.method,
            forgotten: std::cell::Cell::new(false),
            no_vm: std::cell::Cell::new(false),
        })
    }
}

impl Func {
    /// The parameters, each with its place in the scope of a call.
    pub fn params(&self) -> &[Param] {
        &self.read().params
    }

    /// The statements of the body, read the first time they are asked for.
    pub fn body(&self) -> &[S] {
        &self.read().body
    }

    /// The layout of the scope a call makes, `None` for a function not laid out.
    pub fn layout(&self) -> &Lay {
        &self.read().layout
    }

    /// How the register machine runs the function; `None` when it does not, or the function has not been read.
    #[inline]
    pub(crate) fn plan(&self) -> Option<&super::vm::Plan> {
        self.read.get()?.vm.get().map(|p| &**p)
    }

    /// `length`: the parameters before the first with a default or the rest one. Asked of a function that may never
    /// be called, it does not keep what it reads.
    pub fn length(&self) -> usize {
        let count = |params: &[Param]| params.iter().take_while(|p| p.def.is_none() && !p.rest).count();
        match (self.read.get(), &self.text) {
            (Some(read), _) => count(&read.params),
            (None, Some(text)) => count(&text.params::<Box<[Param]>>()),
            (None, None) => 0,
        }
    }

    /// The function read and laid out: the first call does it, or the first time anything needs to know what the
    /// function declares.
    #[inline]
    pub(crate) fn read(&self) -> &Read {
        match self.read.get() {
            Some(read) if read.laid_out.get() => read,
            _ => self.lay_out(),
        }
    }

    #[cold]
    fn lay_out(&self) -> &Read {
        let _code = crate::alloc::for_code();
        let data = DATA_READ.with(|d| d.get());
        let read = self.read.get_or_init(|| match &self.text {
            Some(text) => Read::new(text.params(), text.body()),
            None => Read::new(Box::default(), Box::default()),
        });
        read.laid_out.set(true);
        let context = self.context.take();
        // What is kept for the life of the process stays (`SEAL_NEW`); so does a body with data in it, which a world
        // knows by its address, and one whose frames may be stopped part way.
        let stays = self.text.is_none()
            || self.gen
            || self.is_async
            || data != DATA_READ.with(|d| d.get())
            || super::sealed::SEAL_NEW.with(|s| s.get());
        if !stays {
            self.context.set(context.clone());
            // SAFETY: every function of a program is held by a `Shared` (`Global`, `Cls`, `E`).
            let func = unsafe { Shared::weak_of(self) };
            let _values = crate::alloc::for_values();
            let list = if self.forgotten.get() {
                AGAIN_BYTES.with(|b| b.set(b.get() + self.text.as_ref().map_or(0, Text::len)));
                &READ_AGAIN
            } else {
                &READ
            };
            list.with(|r| {
                let mut read = r.borrow_mut();
                // A process that never rests would keep a handle of every function of every program it dropped.
                if read.len() == read.capacity() {
                    read.retain(|f| f.strong_count() > 0);
                }
                read.push(func);
            });
        }
        super::resolve::func(self, read, context);
        read
    }

    /// Lets go of what was read of the function and of what was made of it.
    ///
    /// # Safety
    ///
    /// The function is not running, and nothing borrows its parameters, its body or its code.
    unsafe fn forget(&self) {
        self.forgotten.set(true);
        // SAFETY: a `OnceCell` is an `UnsafeCell`, so its content may be written through a shared reference, and the
        // caller promises that no borrow of it is left.
        let read = unsafe { (*(&raw const self.read).cast_mut()).take() };
        drop(read);
    }

    /// Runs `f` on the parameters and the body without keeping them: what a part read only to be looked at costs
    /// nothing once `f` returns.
    pub(crate) fn look<R>(&self, f: impl FnOnce(&[Param], &[S]) -> R) -> R {
        match (self.read.get(), &self.text) {
            (Some(read), _) => f(&read.params, &read.body),
            (None, Some(text)) => f(&text.params::<Box<[Param]>>(), &text.body::<Box<[S]>>()),
            (None, None) => f(&[], &[]),
        }
    }

    /// Records the scopes around the function; it is laid out when it is first used.
    pub fn set_context(&self, ctx: Option<Rc<Context>>) {
        self.context.set(ctx);
    }
}

thread_local! {
    /// The functions read for the first time since [`forget_read`] last ran that it may let go of.
    static READ: RefCell<Vec<super::sealed::SharedWeak<Func>>> = const { RefCell::new(Vec::new()) };
    /// Those read again after it let go of them, and the length of their texts.
    static READ_AGAIN: RefCell<Vec<super::sealed::SharedWeak<Func>>> = const { RefCell::new(Vec::new()) };
    static AGAIN_BYTES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    /// How many data literals this thread has read.
    static DATA_READ: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// How much text of functions read again is kept at a rest. Past it they are let go too: the pages of a large program
/// call thousands of functions between them, and one page only some of those.
const AGAIN_KEPT: usize = 1 << 20;

/// Lets go of the bodies of the functions read since this last ran: each is read from the program file again if it is
/// called again. Most of what a program runs while it loads runs once (a module's wrapper, the set-up of a library),
/// and its statements and code would otherwise be held for as long as the process lives. What is read again stays, so
/// a page after a rest is as fast as any, until it comes to more than [`AGAIN_KEPT`]. Returns how many functions were
/// let go.
///
/// # Safety
///
/// No code of any program runs on this thread, nor is stopped part way.
pub(super) unsafe fn forget_read() -> usize {
    let mut read = READ.with(|r| std::mem::take(&mut *r.borrow_mut()));
    if AGAIN_BYTES.with(|b| b.get()) > AGAIN_KEPT {
        AGAIN_BYTES.with(|b| b.set(0));
        read.append(&mut READ_AGAIN.with(|r| std::mem::take(&mut *r.borrow_mut())));
    }
    // Held while they are emptied: a function written in another's body may go with it.
    let funcs: Vec<Shared<Func>> = read.iter().filter_map(|f| f.upgrade()).collect();
    for f in &funcs {
        // SAFETY: the caller's promise; a value made by a function holds the functions written in it, the layouts of
        // its scopes and its data by themselves, never by a place in the body.
        unsafe { f.forget() };
    }
    funcs.len()
}

fn initialiser<'de, D: serde::Deserializer<'de>>(d: D) -> Result<RefCell<Option<E>>, D::Error> {
    Ok(RefCell::new(Option::<E>::deserialize(d)?))
}

#[derive(Deserialize)]
pub struct Computed {
    pub key: E,
    /// `m` a method, `g` a getter, `s` a setter.
    pub kind: Str,
    #[serde(rename = "static")]
    pub is_static: bool,
    pub f: Shared<Func>,
}

#[derive(Deserialize)]
pub struct Param {
    pub pat: Pat,
    pub def: Option<E>,
    #[serde(default)]
    pub rest: bool,
}

#[derive(Deserialize)]
pub struct Field {
    #[serde(default)]
    pub n: String,
    pub v: Option<E>,
    /// A `static { ... }` block, run in order with the static fields.
    pub block: Option<Box<[S]>>,
    #[serde(skip)]
    pub layout: Lay,
}

#[derive(Deserialize)]
pub struct Cls {
    /// Where its text is, for `Function.prototype.toString`.
    #[serde(default, deserialize_with = "src")]
    pub src: Option<Src>,
    /// Methods and accessors whose name is computed (`[key]() {}`), in source order: the key is evaluated when
    /// the class is made.
    #[serde(default)]
    pub computed: Box<[Computed]>,
    pub ext: Option<E>,
    pub ctor: Option<Shared<Func>>,
    pub fields: Box<[Field]>,
    pub methods: IndexMap<String, Shared<Func>>,
    pub getters: Members,
    pub statics: Members,
    #[serde(rename = "staticGetters")]
    pub static_getters: Members,
    #[serde(rename = "staticFields")]
    pub static_fields: Box<[Field]>,
    #[serde(default)]
    pub setters: Members,
    #[serde(default, rename = "staticSetters")]
    pub static_setters: Members,
    /// Fields as TypeScript compiles them without `useDefineForClassFields`: one with an initializer is assigned
    /// (so a setter on the prototype runs), one without is not created at all.
    #[serde(default)]
    pub assign: bool,
    /// Legacy (`experimentalDecorators`) decorators of the members, applied in this order once the class exists.
    #[serde(default, rename = "memberDecorators")]
    pub member_decorators: Box<[MemberDecorators]>,
    /// A class expression's own name (`class B` in `const A = class B {}`), bound to the class in the scope it is
    /// made in before its static parts run.
    #[serde(default, rename = "selfName")]
    pub self_name: Option<Str>,
    /// The class's `name`: its own, or the variable's it is assigned to where it is written.
    #[serde(default)]
    pub name: Option<Str>,
    /// Legacy decorators of the class itself; one that returns a value replaces the class.
    #[serde(default)]
    pub decorators: Box<[E]>,
}

/// The members of a class of one kind (getters, statics, setters): most classes have none of a kind, so an empty
/// list is one pointer, not a table.
#[derive(Default)]
pub struct Members(Option<Box<IndexMap<String, Shared<Func>>>>);

impl Members {
    pub fn values(&self) -> impl Iterator<Item = &Shared<Func>> {
        self.0.iter().flat_map(|m| m.values())
    }
}

impl<'a> IntoIterator for &'a Members {
    type Item = (&'a String, &'a Shared<Func>);
    type IntoIter = Box<dyn Iterator<Item = (&'a String, &'a Shared<Func>)> + 'a>;
    fn into_iter(self) -> Self::IntoIter {
        Box::new(self.0.iter().flat_map(|m| m.iter()))
    }
}

impl<'de> Deserialize<'de> for Members {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let members = IndexMap::<String, Shared<Func>>::deserialize(d)?;
        Ok(Members((!members.is_empty()).then(|| Box::new(members))))
    }
}

#[derive(Deserialize)]
pub struct MemberDecorators {
    pub n: String,
    #[serde(default, rename = "static")]
    pub is_static: bool,
    /// A method or accessor is decorated with its descriptor; a field with `undefined`.
    #[serde(default)]
    pub desc: bool,
    /// In source order; they are applied last to first.
    pub ds: Box<[E]>,
}

#[derive(Deserialize)]
#[serde(remote = "Self")]
pub enum Pat {
    #[serde(rename = "id")]
    Id {
        #[serde(deserialize_with = "name")]
        n: Str,
        #[serde(skip)]
        r: OnceCell<Resolved>,
    },
    #[serde(rename = "obj")]
    Obj {
        props: Box<[PatProp]>,
        rest: Option<Str>,
        /// A `...rest` that is not a plain name: a place in an assignment (`({ ...o.p } = v)`).
        #[serde(default)]
        rp: Option<Box<Pat>>,
    },
    #[serde(rename = "arr")]
    Arr {
        items: Box<[Option<PatItem>]>,
        rest: Option<Str>,
        /// A rest element that is itself a pattern or a place (`[a, ...[b, c]]`, `[...o.list] = xs`).
        #[serde(default)]
        rp: Option<Box<Pat>>,
    },
    /// In a destructuring assignment, any assignable place: `[a[i], a[j]] = [a[j], a[i]]`.
    #[serde(rename = "target")]
    Target { t: Box<E> },
}

thread_local! {
    /// The names a program is written with (variables, globals, the ids of its declarations): each text once.
    static NAMES: std::cell::RefCell<std::collections::HashSet<Str>> = std::cell::RefCell::new(std::collections::HashSet::new());
}

/// A name of the program, shared with every other place that writes the same text.
fn name<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Str, D::Error> {
    decode::with_text(d, |s| {
        NAMES.with(|names| {
            let mut names = names.borrow_mut();
            match names.get(s) {
                Some(found) => found.clone(),
                None => {
                    let _values = crate::alloc::for_values();
                    let made: Str = Str::from(s);
                    // Kept for the life of the process: counting its owners would only write its memory.
                    made.seal();
                    names.insert(made.clone());
                    made
                }
            }
        })
    })
}

fn interned<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Str, D::Error> {
    decode::with_text(d, super::props::intern)
}

#[derive(Deserialize)]
pub struct PatProp {
    /// The property's name; empty when it is computed.
    #[serde(default, deserialize_with = "interned")]
    pub key: Str,
    /// A computed name (`{ [k]: v }`), evaluated each time the pattern binds, before the property is read.
    #[serde(default, rename = "ck")]
    pub computed: Option<E>,
    pub pat: Pat,
    pub def: Option<E>,
}

#[derive(Deserialize)]
pub struct PatItem {
    pub pat: Pat,
    pub def: Option<E>,
}

pub enum TplPart {
    Text(String),
    Expr(E),
}

impl<'de> decode::ByForm<'de> for TplPart {
    const EXPECTING: &'static str = "a part of a template";
    fn text<X: serde::de::Error>(s: &str) -> Result<TplPart, X> {
        Ok(TplPart::Text(s.to_string()))
    }
    fn object<M: serde::de::MapAccess<'de>>(map: M) -> Result<TplPart, M::Error> {
        decode::node_in(map).map(TplPart::Expr)
    }
}

impl<'de> Deserialize<'de> for TplPart {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<TplPart, D::Error> {
        decode::by_form(d)
    }
}

#[derive(Deserialize)]
pub struct Case {
    pub test: Option<E>,
    pub body: Box<[S]>,
}

#[derive(Deserialize)]
#[serde(remote = "Self")]
pub enum S {
    #[serde(rename = "let")]
    Let { pat: Pat, v: E },
    #[serde(rename = "ret")]
    Ret { v: E },
    #[serde(rename = "expr")]
    Expr { v: E },
    #[serde(rename = "if")]
    If {
        c: E,
        t: Box<[S]>,
        e: Box<[S]>,
        #[serde(skip)]
        lt: Lay,
        #[serde(skip)]
        le: Lay,
    },
    #[serde(rename = "block")]
    Block {
        body: Box<[S]>,
        #[serde(skip)]
        l: Lay,
    },
    #[serde(rename = "for-of")]
    ForOf {
        pat: Pat,
        of: Box<E>,
        body: Box<[S]>,
        #[serde(skip)]
        l: Lay,
        /// `for await`: each step's result, and each value of a synchronous iterator, is awaited.
        #[serde(default, rename = "await")]
        aw: bool,
    },
    #[serde(rename = "for-in")]
    ForIn {
        pat: Pat,
        of: Box<E>,
        body: Box<[S]>,
        #[serde(skip)]
        l: Lay,
    },
    #[serde(rename = "for")]
    For {
        init: Box<[S]>,
        c: Box<E>,
        step: Box<E>,
        body: Box<[S]>,
        #[serde(skip)]
        lo: Lay,
        #[serde(skip)]
        lb: Lay,
    },
    #[serde(rename = "while")]
    While {
        c: E,
        body: Box<[S]>,
        #[serde(skip)]
        l: Lay,
    },
    #[serde(rename = "do")]
    Do {
        c: E,
        body: Box<[S]>,
        #[serde(skip)]
        l: Lay,
    },
    #[serde(rename = "break")]
    Break { label: Option<String> },
    #[serde(rename = "continue")]
    Continue { label: Option<String> },
    #[serde(rename = "throw")]
    Throw { v: E },
    #[serde(rename = "try")]
    Try {
        body: Box<[S]>,
        param: Option<Box<Pat>>,
        handler: Option<Box<[S]>>,
        fin: Option<Box<[S]>>,
        #[serde(skip)]
        lb: Lay,
        #[serde(skip)]
        lc: Lay,
        #[serde(skip)]
        lf: Lay,
    },
    #[serde(rename = "switch")]
    Switch {
        v: E,
        cases: Box<[Case]>,
        #[serde(skip)]
        l: Lay,
    },
    #[serde(rename = "label")]
    Label { label: String, body: Box<[S]> },
}

#[derive(Deserialize)]
#[serde(remote = "Self")]
pub enum E {
    #[serde(rename = "lit")]
    Lit(Lit),
    #[serde(rename = "undef")]
    Undef,
    /// Code the compiler could not translate (allowed with `--allow-problems`): reaching it fails the render
    /// with `LyiteUnsupported`, which no `catch` in the program takes, so it can never pass for a value.
    #[serde(rename = "untranslated")]
    Untranslated { what: Box<str> },
    #[serde(rename = "var")]
    Var {
        #[serde(deserialize_with = "name")]
        n: Str,
        #[serde(skip)]
        r: OnceCell<Resolved>,
    },
    #[serde(rename = "this")]
    This,
    #[serde(rename = "super")]
    Super,
    #[serde(rename = "global")]
    Global {
        #[serde(deserialize_with = "name")]
        n: Str,
    },
    #[serde(rename = "host")]
    Host {
        #[serde(deserialize_with = "name")]
        n: Str,
    },
    #[serde(rename = "react")]
    React {
        #[serde(deserialize_with = "name")]
        n: Str,
    },
    #[serde(rename = "ref")]
    Ref {
        #[serde(deserialize_with = "name")]
        id: Str,
        /// The global's place, from `Program::global_index`.
        #[serde(skip)]
        g: OnceCell<usize>,
    },
    #[serde(rename = "get")]
    Get {
        o: Box<E>,
        p: Box<E>,
        #[serde(default)]
        opt: bool,
        #[serde(default)]
        chain: bool,
    },
    #[serde(rename = "call")]
    Call {
        f: Box<E>,
        a: Box<[E]>,
        #[serde(default)]
        opt: bool,
        #[serde(default)]
        chain: bool,
    },
    #[serde(rename = "super-call")]
    SuperCall { a: Box<[E]> },
    #[serde(rename = "new")]
    New { f: Box<E>, a: Box<[E]> },
    #[serde(rename = "cond")]
    Cond { c: Box<E>, t: Box<E>, e: Box<E> },
    #[serde(rename = "un")]
    Un { op: Op, a: Box<E> },
    #[serde(rename = "update")]
    Update { op: Op, prefix: bool, t: Box<E> },
    #[serde(rename = "seq")]
    Seq { items: Box<[E]> },
    #[serde(rename = "delete")]
    Delete { t: Box<E> },
    #[serde(rename = "assign")]
    Assign { op: Op, t: Box<E>, v: Box<E> },
    #[serde(rename = "logic")]
    Logic { op: Op, a: Box<E>, b: Box<E> },
    #[serde(rename = "bin")]
    Bin { op: Op, a: Box<E>, b: Box<E> },
    /// A long run of one operator, `a || b || c || …` or `a + b + c + …`, evaluated left to right as the nested
    /// `bin` or `logic` nodes it stands for. Written flat so a run of hundreds does not nest hundreds deep.
    #[serde(rename = "chain")]
    Chain { op: Op, items: Box<[E]> },
    #[serde(rename = "arr")]
    Arr { items: Box<[E]> },
    #[serde(rename = "obj")]
    Obj { props: Box<[E]> },
    #[serde(rename = "prop")]
    Prop { key: Box<E>, v: Box<E> },
    #[serde(rename = "getter")]
    Getter {
        key: Box<E>,
        #[serde(rename = "fn")]
        func: Shared<Func>,
    },
    #[serde(rename = "setter")]
    Setter {
        key: Box<E>,
        #[serde(rename = "fn")]
        func: Shared<Func>,
    },
    #[serde(rename = "spread")]
    Spread { v: Box<E> },
    #[serde(rename = "fn")]
    Fn {
        #[serde(rename = "fn")]
        func: Shared<Func>,
    },
    #[serde(rename = "class")]
    Class { cls: Rc<Cls> },
    #[serde(rename = "el")]
    El(Box<El>),
    #[serde(rename = "regex")]
    Regex(Box<RegexLit>),
    /// A BigInt literal, its digits in base 10 (`-12`); read once, a new value each time it is evaluated.
    #[serde(rename = "bigint")]
    BigInt {
        v: Box<str>,
        #[serde(skip)]
        parsed: OnceCell<Rc<super::bigint::BigInt>>,
    },
    #[serde(rename = "tpl")]
    Tpl { parts: Box<[TplPart]> },
    #[serde(rename = "await")]
    Await { v: Box<E> },
    /// `yield v`, or with `d` `yield* v`, inside a generator's body.
    #[serde(rename = "yield")]
    Yield {
        v: Option<Box<E>>,
        #[serde(default)]
        d: bool,
    },
    #[serde(rename = "import")]
    Import { a: Box<[E]>, ns: Option<Box<E>> },
    #[serde(rename = "ns")]
    Ns {
        #[serde(deserialize_with = "name")]
        id: Str,
    },
    #[serde(rename = "pattern")]
    Pattern { pat: Box<Pat> },
}

decode::nodes!(Pat, S, E);

/// An element written in the code. Boxed in [`E`], where it is rare, so the node every expression is stays small.
#[derive(Deserialize)]
pub struct El {
    #[serde(rename = "type")]
    pub ty: E,
    pub props: Box<[E]>,
    pub children: Box<[E]>,
}

/// A regular expression written in the code, boxed in [`E`] for the same reason.
#[derive(Deserialize)]
pub struct RegexLit {
    pub src: Box<str>,
    pub flags: Box<str>,
}

/// A literal value. A primitive is made once, when the program is loaded, and shared by every world; data (an
/// object or array) is made once per world, the first time it is read, so no world can change another's.
#[derive(Deserialize)]
#[serde(from = "LitText")]
pub enum Lit {
    Prim(V),
    // Data is shared (`Rc`) so a world's cache of what it made from it can hold it: the cache finds it by its
    // address, which nothing else can take while the cache holds it, though the expression it was written in is
    // let go (see `Global::init`).
    Data(Rc<serde_json::Value>),
    /// Data kept as its JSON text and parsed when first read: a program may carry large data, every language of
    /// a dictionary, that a render never touches.
    Text(Rc<str>),
    /// Data the build wrote to a file of its own beside the program, read when first used, so that it takes no
    /// memory until then. The path is relative to the program file.
    File(Rc<str>),
}

/// A literal as the program file writes it.
#[derive(Deserialize)]
struct LitText {
    #[serde(default)]
    v: serde_json::Value,
    #[serde(default)]
    j: Option<String>,
    #[serde(default)]
    file: Option<String>,
}

impl From<LitText> for Lit {
    fn from(l: LitText) -> Lit {
        if l.j.is_some() || l.file.is_some() || l.v.is_object() || l.v.is_array() {
            DATA_READ.with(|d| d.set(d.get() + 1));
        }
        match (l.j, l.file) {
            (Some(j), _) => Lit::Text(j.into()),
            (None, Some(f)) => Lit::File(f.into()),
            (None, None) if l.v.is_object() || l.v.is_array() => Lit::Data(Rc::new(l.v)),
            // A string written in the code is shared with every other place that writes the same text, so a
            // property name read here and stored there is the same memory (see `props::intern`).
            (None, None) => Lit::Prim(match &l.v {
                serde_json::Value::String(s) => {
                    let s = super::props::intern(s);
                    // A literal of code kept for the life of the process: counting its owners would only write it.
                    if super::sealed::SEAL_NEW.with(|n| n.get()) {
                        s.seal();
                    }
                    V::Str(s)
                }
                v => V::from_json(v),
            }),
        }
    }
}

/// Every operator the compiler writes. An [`Op`] names one by its place here, so a node holds no text of its own.
const KNOWN: [&str; 46] = [
    "!",
    "!=",
    "!==",
    "%",
    "%=",
    "&",
    "&&",
    "&&=",
    "&=",
    "*",
    "**",
    "**=",
    "*=",
    "+",
    "++",
    "+=",
    "-",
    "--",
    "-=",
    "/",
    "/=",
    "<",
    "<<",
    "<<=",
    "<=",
    "=",
    "==",
    "===",
    ">",
    ">=",
    ">>",
    ">>=",
    ">>>",
    ">>>=",
    "??",
    "??=",
    "^",
    "^=",
    "in",
    "instanceof",
    "typeof",
    "void",
    "|",
    "|=",
    "||",
    "||=",
];

/// Operators not in [`KNOWN`] (a program from a newer compiler), each text once, kept for the life of the process.
static EXTRA: std::sync::Mutex<Vec<&'static str>> = std::sync::Mutex::new(Vec::new());

/// An operator as the program writes it, with a code worked out when the program is read: the interpreter
/// branches on the code instead of comparing the text at every step. It reads as its text everywhere else.
#[derive(Clone, Copy)]
pub struct Op {
    /// The operator's place in [`KNOWN`], then in `EXTRA`.
    id: u16,
    /// The operator itself.
    pub code: OpCode,
    /// For a compound assignment (`+=`), the operator it applies; otherwise the operator itself.
    pub bin: OpCode,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum OpCode {
    Add,
    Sub,
    Mul,
    Div,
    Rem,
    Lt,
    Gt,
    Le,
    Ge,
    StrictEq,
    StrictNe,
    Eq,
    Ne,
    BitAnd,
    BitOr,
    BitXor,
    Shl,
    Shr,
    UShr,
    And,
    Or,
    Nullish,
    Not,
    Inc,
    Dec,
    Assign,
    Other,
}

impl OpCode {
    fn of(text: &str) -> OpCode {
        match text {
            "+" => OpCode::Add,
            "-" => OpCode::Sub,
            "*" => OpCode::Mul,
            "/" => OpCode::Div,
            "%" => OpCode::Rem,
            "<" => OpCode::Lt,
            ">" => OpCode::Gt,
            "<=" => OpCode::Le,
            ">=" => OpCode::Ge,
            "===" => OpCode::StrictEq,
            "!==" => OpCode::StrictNe,
            "==" => OpCode::Eq,
            "!=" => OpCode::Ne,
            "&" => OpCode::BitAnd,
            "|" => OpCode::BitOr,
            "^" => OpCode::BitXor,
            "<<" => OpCode::Shl,
            ">>" => OpCode::Shr,
            ">>>" => OpCode::UShr,
            "&&" => OpCode::And,
            "||" => OpCode::Or,
            "??" => OpCode::Nullish,
            "!" => OpCode::Not,
            "++" => OpCode::Inc,
            "--" => OpCode::Dec,
            "=" => OpCode::Assign,
            _ => OpCode::Other,
        }
    }
}

impl std::fmt::Display for Op {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self)
    }
}

impl std::ops::Deref for Op {
    type Target = str;
    fn deref(&self) -> &str {
        match KNOWN.get(self.id as usize) {
            Some(text) => text,
            None => EXTRA.lock().map(|e| e[self.id as usize - KNOWN.len()]).unwrap_or(""),
        }
    }
}

impl<'de> Deserialize<'de> for Op {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        decode::with_text(d, Op::of)?.map_err(serde::de::Error::custom)
    }
}

impl Op {
    fn of(text: &str) -> Result<Op, &'static str> {
        let code = OpCode::of(text);
        // `<=`, `>=`, `==` and `!=` end in `=` but compare; only the others are compound assignments.
        let bin = match text.strip_suffix('=') {
            Some(base) if code == OpCode::Other && !base.is_empty() => OpCode::of(base),
            _ => code,
        };
        let id = match KNOWN.iter().position(|k| *k == text) {
            Some(i) => i,
            None => {
                let mut extra = EXTRA.lock().map_err(|_| "operator table")?;
                let at = match extra.iter().position(|k| *k == text) {
                    Some(i) => i,
                    None => {
                        extra.push(Box::leak(text.to_string().into_boxed_str()));
                        extra.len() - 1
                    }
                };
                KNOWN.len() + at
            }
        };
        let id = u16::try_from(id).map_err(|_| "too many operators")?;
        Ok(Op { id, code, bin })
    }
}

#[cfg(test)]
mod size {
    /// What every node of a parsed program costs: a function's statements are one array of `S`, so the largest
    /// statement sets the size of all of them; the rare large ones keep their parts in boxes.
    #[test]
    fn nodes_stay_small() {
        use super::*;
        assert!(std::mem::size_of::<E>() <= 32);
        assert!(std::mem::size_of::<S>() <= 104);
    }
}

#[cfg(test)]
mod source_text_tests {
    use super::file_text;

    #[test]
    fn a_text_is_read_by_its_place_in_the_file() {
        let path = std::env::temp_dir().join(format!("lyite-source-{}", std::process::id()));
        std::fs::write(&path, "let a = \"\u{436}\"; function f() {}").unwrap();
        let text = |start, end| file_text(&path, start, end).map(|t| t.to_string());
        assert_eq!(text(13, 28).as_deref(), Some(" function f() {"));
        assert_eq!(text(8, 12).as_deref(), Some("\"\u{436}\""));
        // Inside a character, past the end, or backwards: no text.
        assert_eq!(text(10, 12), None);
        assert_eq!(text(13, 400), None);
        assert_eq!(text(12, 8), None);
        std::fs::remove_file(&path).unwrap();
        assert_eq!(text(8, 12), None);
    }
}
