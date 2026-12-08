//! The translated program, as the compiler writes it (`compiler/src/translate.ts`): every function, class
//! and module value the entry components reach, as trees of expressions and statements.

use indexmap::IndexMap;
use serde::Deserialize;
use std::cell::{OnceCell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

use super::lazy::{self, Context, Lazy};
use super::value::{Layout, Resolved, V};

/// The layout of a scope, filled in by the loader (`resolve.rs`); empty means no scope is made there.
pub type Lay = OnceCell<Rc<Layout>>;

#[derive(Deserialize)]
pub struct Program {
    pub version: u32,
    pub entries: HashMap<String, String>,
    pub globals: HashMap<Rc<str>, LazyGlobal>,
    /// Each global's place among the interpreter's module values, given when the program is loaded.
    #[serde(skip)]
    pub global_index: Rc<HashMap<Rc<str>, usize>>,
    #[serde(default)]
    pub problems: Vec<String>,
    /// Module namespaces (`import * as m`, `import()`), by module: each export and the value it stands for.
    #[serde(default)]
    pub modules: HashMap<String, IndexMap<String, E>>,
    /// What evaluating a module runs, in order, the first time `import()` loads it.
    #[serde(default)]
    pub inits: HashMap<String, LazyExprs>,
    /// A statically imported module's top-level statements, run once before an entry that imports it is called.
    #[serde(default)]
    pub effects: HashMap<String, LazyExprs>,
    /// For each entry, the modules whose `effects` run before its first call, in evaluation order.
    #[serde(default)]
    pub boot: HashMap<String, Vec<String>>,
    /// Where the build shipped the files the program's modules read beside themselves
    /// (`readFileSync(new URL("./x.json", import.meta.url))`), relative to the program file.
    #[serde(default, rename = "filesDir")]
    pub files_dir: Option<String>,
    /// The directory of the program file, where data written beside it ([`Lit::file`]) is read from.
    #[serde(skip)]
    pub dir: Option<std::path::PathBuf>,
    /// The prelude this program was built against, by its path from the program file; loaded with it.
    #[serde(default)]
    pub link: Option<String>,
    /// The directories and shipped files of the preludes loaded with this program, nearest first: what this
    /// program's own directory does not hold is read from them.
    #[serde(skip)]
    pub linked: Vec<(std::path::PathBuf, Option<String>)>,
    /// The text of each module a function or class was written in ([`Src`]): inline, or a file beside the program.
    #[serde(default)]
    pub sources: Vec<SourceText>,
    /// The sources of this program and of each prelude loaded with it, by [`Src::set`]: where their files are read
    /// from, and each text once it has been read.
    #[serde(skip)]
    pub source_sets: HashMap<u16, SourceSet>,
}

/// A module's text, as the program holds it.
#[derive(Deserialize)]
#[serde(untagged)]
pub enum SourceText {
    Text(Rc<str>),
    File { file: String },
}

/// The module texts of one program file.
pub struct SourceSet {
    pub dir: Option<std::path::PathBuf>,
    pub texts: Vec<SourceText>,
    pub read: RefCell<HashMap<u32, Rc<str>>>,
}

/// Where a function's or class's text is: the program file it came from (0 for the program, 1 for its prelude, and
/// so on), its module there, and the UTF-8 byte range in that module's text.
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
    pub fn source_text(&self, src: Src) -> Option<Rc<str>> {
        let set = self.source_sets.get(&src.set)?;
        let text = {
            let cached = set.read.borrow().get(&src.file).cloned();
            match cached {
                Some(t) => t,
                None => {
                    let t: Rc<str> = match set.texts.get(src.file as usize)? {
                        SourceText::Text(t) => t.clone(),
                        SourceText::File { file } => {
                            let path = set.dir.as_ref()?.join(file);
                            Rc::from(std::fs::read_to_string(path).ok()?)
                        }
                    };
                    set.read.borrow_mut().insert(src.file, t.clone());
                    t
                }
            }
        };
        text.get(src.start as usize..src.end as usize).map(Rc::from)
    }

    /// Makes the program's own sources set `set`, read from `dir`.
    pub fn own_sources(&mut self, set: u16, dir: Option<std::path::PathBuf>) {
        let texts = std::mem::take(&mut self.sources);
        self.source_sets.insert(
            set,
            SourceSet {
                dir,
                texts,
                read: RefCell::new(HashMap::new()),
            },
        );
    }
}

impl Program {
    /// Reads a file a module shipped beside itself, by its path from the program's root. Nothing outside the
    /// shipped files can be named: no absolute path, no `..`.
    pub fn read_file(&self, path: &str) -> Result<String, String> {
        let own = self.dir.clone().map(|dir| (dir, self.files_dir.clone()));
        let mut last = Err(format!("{path}: this program ships no files"));
        for (dir, files) in own.iter().chain(self.linked.iter()) {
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
        let dir = self
            .dir
            .as_ref()
            .ok_or_else(|| format!("data file {file}: a program with data files is loaded from its file"))?;
        let path = dir.join(file);
        let first = std::fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()));
        if first.is_ok() {
            return first;
        }
        for (dir, _) in &self.linked {
            if let Ok(text) = std::fs::read_to_string(dir.join(file)) {
                return Ok(text);
            }
        }
        first
    }
}

/// A declaration of the program, made ready the first time it is used.
///
/// A page uses a fraction of what a program declares (a prelude carries a whole framework, admin screens
/// included), and a declaration made ready is several times the size of its text. A program loaded from its file
/// therefore keeps only where each declaration is in that file, and reads it from there when it is first used.
/// One loaded from text keeps the declaration's text until then.
pub struct LazyGlobal {
    source: GlobalSource,
    ready: OnceCell<Box<Result<Global, String>>>,
}

/// Where a declaration's text is, and the program file it is part of, for [`Src::set`].
enum GlobalSource {
    Text(Box<serde_json::value::RawValue>, u16),
    File {
        file: Rc<std::fs::File>,
        at: u64,
        len: usize,
        set: u16,
    },
}

/// The program file being read, so each declaration can remember where in it it is. Set by [`Program::load`]
/// while its text is parsed.
struct Loading {
    base: usize,
    file: Rc<std::fs::File>,
}

thread_local! {
    static LOADING: std::cell::RefCell<Option<Loading>> = const { std::cell::RefCell::new(None) };
}

impl GlobalSource {
    /// Where the text `raw` is: its place in the program file being read, or the text itself.
    fn of(raw: &serde_json::value::RawValue) -> GlobalSource {
        let set = source_set();
        LOADING.with(|l| match &*l.borrow() {
            Some(loading) => GlobalSource::File {
                file: loading.file.clone(),
                at: (raw.get().as_ptr() as usize - loading.base) as u64,
                len: raw.get().len(),
                set,
            },
            None => GlobalSource::Text(raw.to_owned(), set),
        })
    }

    fn parse<T: serde::de::DeserializeOwned>(&self) -> Result<T, String> {
        match self {
            GlobalSource::Text(raw, set) => in_set(*set, || serde_json::from_str(raw.get()).map_err(|e| e.to_string())),
            GlobalSource::File { file, at, len, set } => in_set(*set, || {
                let text = lazy::read_at(file, *at, *len)?;
                lazy::parse_at(file, *at, &text)
            }),
        }
    }
}

impl<'de> Deserialize<'de> for LazyGlobal {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let raw = <&'de serde_json::value::RawValue>::deserialize(d)?;
        Ok(LazyGlobal {
            source: GlobalSource::of(raw),
            ready: OnceCell::new(),
        })
    }
}

/// A list of expressions a module runs (`inits`, `effects`), read and laid out the first time it is asked for: a
/// page runs the top level of the modules it imports, not of every module the program holds.
pub struct LazyExprs {
    source: GlobalSource,
    ready: OnceCell<Result<Vec<E>, String>>,
}

impl<'de> Deserialize<'de> for LazyExprs {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let raw = <&'de serde_json::value::RawValue>::deserialize(d)?;
        Ok(LazyExprs {
            source: GlobalSource::of(raw),
            ready: OnceCell::new(),
        })
    }
}

impl LazyExprs {
    pub fn get(&self, prog: &Program) -> Result<&[E], String> {
        self.ready
            .get_or_init(|| {
                let list: Vec<E> = self
                    .source
                    .parse()
                    .map_err(|e| format!("a module of the program: {e}"))?;
                super::resolve::exprs(prog, &list);
                Ok(list)
            })
            .as_deref()
            .map_err(Clone::clone)
    }
}

impl LazyGlobal {
    /// The declaration, read and laid out (`resolve.rs`) the first time it is asked for.
    pub fn get(&self, prog: &Program) -> Result<&Global, String> {
        self.ready
            .get_or_init(|| {
                Box::new((|| {
                    let global: Global = self
                        .source
                        .parse()
                        .map_err(|e| format!("a declaration of the program: {e}"))?;
                    super::resolve::global(prog, &global);
                    Ok(global)
                })())
            })
            .as_ref()
            .as_ref()
            .map_err(Clone::clone)
    }
}

impl Program {
    /// Reads a program file. Its declarations stay in the file until they are used ([`LazyGlobal`]); the file
    /// stays open for that.
    pub fn load(path: &std::path::Path) -> Result<Program, String> {
        Program::load_set(path, 0)
    }

    /// Reads a program file as sources set `set` ([`Src::set`]): the program 0, its prelude 1, and so on.
    pub fn load_set(path: &std::path::Path, set: u16) -> Result<Program, String> {
        let file = std::fs::File::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
        // Mapped, not read into the heap: the text is needed only while it is parsed (see `mapped.rs`).
        let mapped = super::mapped::Mapped::of(&file).map_err(|e| format!("{}: {e}", path.display()))?;
        let text = std::str::from_utf8(mapped.bytes())
            .map_err(|e| format!("{}: stream did not contain valid UTF-8: {e}", path.display()))?;
        LOADING.with(|l| {
            *l.borrow_mut() = Some(Loading {
                base: text.as_ptr() as usize,
                file: Rc::new(file),
            })
        });
        let program = in_set(set, || {
            serde_json::from_str(text).map_err(|e| format!("{}: {e}", path.display()))
        });
        LOADING.with(|l| *l.borrow_mut() = None);
        program
    }
}

#[derive(Deserialize)]
pub struct Global {
    pub init: Option<E>,
    #[serde(rename = "fn")]
    pub func: Option<Rc<Func>>,
    pub cls: Option<Rc<Cls>>,
    /// A module-level `var`: read while its own initialiser runs (`var E = f(E || {})`), it is `undefined`, as a
    /// hoisted `var` is, where a `let` or `const` is not initialised yet.
    #[serde(default, rename = "var")]
    pub is_var: bool,
}

#[derive(Deserialize)]
pub struct Func {
    /// The body made ready to run, the first time the function is called. Declared first so it is dropped
    /// before the nodes its closures point into.
    #[serde(skip)]
    pub compiled: OnceCell<Box<super::compile::Body>>,
    /// Where its text is, for `Function.prototype.toString`.
    #[serde(default, deserialize_with = "src")]
    pub src: Option<Src>,
    params: Lazy<Box<[Param]>>,
    body: Lazy<Box<[S]>>,
    #[serde(default)]
    pub arrow: bool,
    #[serde(default, rename = "async")]
    pub is_async: bool,
    #[serde(default)]
    pub gen: bool,
    /// Whether the function reads `arguments`, so the list is made only for one that does.
    #[serde(default)]
    pub args: bool,
    /// The function's `name`: its own, or the one of the variable or key it is assigned to where it is written.
    #[serde(default)]
    pub name: Option<Rc<str>>,
    /// A method or accessor (`{ m() {} }`, a class's `get x()`): no constructor, so it has no `prototype`.
    #[serde(default)]
    pub method: bool,
    #[serde(skip)]
    pub(super) layout: Lay,
    #[serde(skip)]
    laid_out: std::cell::Cell<bool>,
    #[serde(skip)]
    context: std::cell::Cell<Option<Rc<Context>>>,
}

impl Func {
    /// The parameters, read the first time they are asked for. Their places are worked out when the function is
    /// laid out ([`Func::layout`]), which a call does before it binds them.
    pub fn params(&self) -> &[Param] {
        self.params.get()
    }

    /// The statements of the body, read the first time they are asked for.
    pub fn body(&self) -> &[S] {
        self.force().1
    }

    /// The layout of the scope a call makes, `None` for a function not laid out.
    pub fn layout(&self) -> &Lay {
        self.force();
        &self.layout
    }

    /// Reads the parameters and the body and lays out the function's scope, once: the first call, or the first time
    /// anything needs to know what the function declares.
    fn force(&self) -> (&[Param], &[S]) {
        let (params, body) = (self.params.get(), self.body.get());
        if !self.laid_out.replace(true) {
            super::resolve::func(self, params, body, self.context.take());
        }
        (params, body)
    }

    /// Records the scopes around the function; it is laid out when it is first used.
    pub fn set_context(&self, ctx: Option<Rc<Context>>) {
        self.context.set(ctx);
    }
}

#[derive(Deserialize)]
pub struct Computed {
    pub key: E,
    /// `m` a method, `g` a getter, `s` a setter.
    pub kind: Rc<str>,
    #[serde(rename = "static")]
    pub is_static: bool,
    pub f: Rc<Func>,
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
    pub ctor: Option<Rc<Func>>,
    pub fields: Box<[Field]>,
    pub methods: IndexMap<String, Rc<Func>>,
    pub getters: IndexMap<String, Rc<Func>>,
    pub statics: IndexMap<String, Rc<Func>>,
    #[serde(rename = "staticGetters")]
    pub static_getters: IndexMap<String, Rc<Func>>,
    #[serde(rename = "staticFields")]
    pub static_fields: Box<[Field]>,
    #[serde(default)]
    pub setters: IndexMap<String, Rc<Func>>,
    #[serde(default, rename = "staticSetters")]
    pub static_setters: IndexMap<String, Rc<Func>>,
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
    pub self_name: Option<Rc<str>>,
    /// The class's `name`: its own, or the variable's it is assigned to where it is written.
    #[serde(default)]
    pub name: Option<Rc<str>>,
    /// Legacy decorators of the class itself; one that returns a value replaces the class.
    #[serde(default)]
    pub decorators: Box<[E]>,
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
#[serde(tag = "k")]
pub enum Pat {
    #[serde(rename = "id")]
    Id {
        #[serde(deserialize_with = "name")]
        n: Rc<str>,
        #[serde(skip)]
        r: OnceCell<Resolved>,
    },
    #[serde(rename = "obj")]
    Obj {
        props: Box<[PatProp]>,
        rest: Option<Rc<str>>,
        /// A `...rest` that is not a plain name: a place in an assignment (`({ ...o.p } = v)`).
        #[serde(default)]
        rp: Option<Box<Pat>>,
    },
    #[serde(rename = "arr")]
    Arr {
        items: Box<[Option<PatItem>]>,
        rest: Option<Rc<str>>,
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
    static NAMES: std::cell::RefCell<std::collections::HashSet<Rc<str>>> = std::cell::RefCell::new(std::collections::HashSet::new());
}

/// A name of the program, shared with every other place that writes the same text.
fn name<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Rc<str>, D::Error> {
    let s = <std::borrow::Cow<'de, str>>::deserialize(d)?;
    Ok(NAMES.with(|names| {
        let mut names = names.borrow_mut();
        match names.get(&*s) {
            Some(found) => found.clone(),
            None => {
                let made: Rc<str> = Rc::from(&*s);
                names.insert(made.clone());
                made
            }
        }
    }))
}

fn interned<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Rc<str>, D::Error> {
    let s = <std::borrow::Cow<'de, str>>::deserialize(d)?;
    Ok(super::props::intern(&s))
}

#[derive(Deserialize)]
pub struct PatProp {
    /// The property's name; empty when it is computed.
    #[serde(default, deserialize_with = "interned")]
    pub key: Rc<str>,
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

#[derive(Deserialize)]
#[serde(untagged)]
pub enum TplPart {
    Text(String),
    Expr(E),
}

#[derive(Deserialize)]
pub struct Case {
    pub test: Option<E>,
    pub body: Box<[S]>,
}

#[derive(Deserialize)]
#[serde(tag = "k")]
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
        of: E,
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
        of: E,
        body: Box<[S]>,
        #[serde(skip)]
        l: Lay,
    },
    #[serde(rename = "for")]
    For {
        init: Box<[S]>,
        c: E,
        step: E,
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
        param: Option<Pat>,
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
#[serde(tag = "k")]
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
        n: Rc<str>,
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
        n: Rc<str>,
    },
    #[serde(rename = "host")]
    Host {
        #[serde(deserialize_with = "name")]
        n: Rc<str>,
    },
    #[serde(rename = "react")]
    React {
        #[serde(deserialize_with = "name")]
        n: Rc<str>,
    },
    #[serde(rename = "ref")]
    Ref {
        #[serde(deserialize_with = "name")]
        id: Rc<str>,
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
        func: Rc<Func>,
    },
    #[serde(rename = "setter")]
    Setter {
        key: Box<E>,
        #[serde(rename = "fn")]
        func: Rc<Func>,
    },
    #[serde(rename = "spread")]
    Spread { v: Box<E> },
    #[serde(rename = "fn")]
    Fn {
        #[serde(rename = "fn")]
        func: Rc<Func>,
    },
    #[serde(rename = "class")]
    Class { cls: Rc<Cls> },
    #[serde(rename = "el")]
    El {
        #[serde(rename = "type")]
        ty: Box<E>,
        props: Box<[E]>,
        children: Box<[E]>,
    },
    #[serde(rename = "regex")]
    Regex { src: Box<str>, flags: Box<str> },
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
        id: Rc<str>,
    },
    #[serde(rename = "pattern")]
    Pattern { pat: Pat },
}

/// A literal value. A primitive is made once, when the program is loaded, and shared by every world; data (an
/// object or array) is made once per world, the first time it is read, so no world can change another's.
#[derive(Deserialize)]
#[serde(from = "LitText")]
pub enum Lit {
    Prim(V),
    Data(Box<serde_json::Value>),
    /// Data kept as its JSON text and parsed when first read: a program may carry large data, every language of
    /// a dictionary, that a render never touches.
    Text(Box<str>),
    /// Data the build wrote to a file of its own beside the program, read when first used, so that it takes no
    /// memory until then. The path is relative to the program file.
    File(Box<str>),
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
        match (l.j, l.file) {
            (Some(j), _) => Lit::Text(j.into()),
            (None, Some(f)) => Lit::File(f.into()),
            (None, None) if l.v.is_object() || l.v.is_array() => Lit::Data(Box::new(l.v)),
            // A string written in the code is shared with every other place that writes the same text, so a
            // property name read here and stored there is the same memory (see `props::intern`).
            (None, None) => Lit::Prim(match &l.v {
                serde_json::Value::String(s) => V::Str(super::props::intern(s)),
                v => V::from_json(v),
            }),
        }
    }
}

/// An operator as the program writes it, with a code worked out when the program is read: the interpreter
/// branches on the code instead of comparing the text at every step. It reads as its text everywhere else.
pub struct Op {
    text: Box<str>,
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
        f.write_str(&self.text)
    }
}

impl std::ops::Deref for Op {
    type Target = str;
    fn deref(&self) -> &str {
        &self.text
    }
}

impl<'de> Deserialize<'de> for Op {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let text = <std::borrow::Cow<'de, str>>::deserialize(d)?;
        let code = OpCode::of(&text);
        // `<=`, `>=`, `==` and `!=` end in `=` but compare; only the others are compound assignments.
        let bin = match text.strip_suffix('=') {
            Some(base) if code == OpCode::Other && !base.is_empty() => OpCode::of(base),
            _ => code,
        };
        Ok(Op {
            text: text.into(),
            code,
            bin,
        })
    }
}
