//! The state of one translation, and the small things every part of it asks for: where a node is, a problem
//! reported against it, the id a declaration is known by, and the places a function's text is kept.

use indexmap::{IndexMap, IndexSet};
use oxc_span::Span;
use serde_json::{json, Map, Value};
use std::cell::RefCell;
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::rc::Rc;

use super::config::BuildConfig;
use super::json::num;
use super::store::{Decl, DeclKind, File, FileId, Store};
use super::tsconfig::Options;

pub type Scope = Rc<RefCell<HashSet<String>>>;
pub type Scopes = Vec<Scope>;

pub fn scope() -> Scope {
    Rc::new(RefCell::new(HashSet::new()))
}

pub fn scope_of(names: &[&str]) -> Scope {
    Rc::new(RefCell::new(names.iter().map(|s| s.to_string()).collect()))
}

pub fn has(l: &Scopes, name: &str) -> bool {
    l.iter().any(|s| s.borrow().contains(name))
}

pub fn pushed(l: &Scopes, s: &Scope) -> Scopes {
    let mut v = l.clone();
    v.push(s.clone());
    v
}

/// What a program built against a prelude takes from it: the prelude's `exposed`, `modules` and `exposedBoot`.
pub struct Link {
    pub exposed: IndexMap<String, String>,
    pub exposed_boot: Vec<String>,
    pub modules: Map<String, Value>,
}

/// The program, as the translation builds it.
/// A finished piece of the program, kept as its JSON text: a tree of `Value`s costs ten times its text in memory,
/// and a program is held whole until it is written.
pub struct Packed(Box<str>);

impl Packed {
    pub fn new(v: &Value) -> Packed {
        Packed(serde_json::to_string(v).unwrap_or_default().into_boxed_str())
    }

    /// The value it was made from (numbers keep their kind: a float prints with its point and reads back as one).
    pub fn value(&self) -> Value {
        serde_json::from_str(&self.0).unwrap_or(Value::Null)
    }

    /// Whether it is `[]`.
    pub fn is_empty_list(&self) -> bool {
        &*self.0 == "[]"
    }
}

pub struct Out {
    pub entries: Map<String, Value>,
    pub globals: IndexMap<String, Packed>,
    pub modules: IndexMap<String, Packed>,
    pub inits: IndexMap<String, Packed>,
    pub effects: IndexMap<String, Packed>,
    pub boot: IndexMap<String, Vec<String>>,
    pub problems: Vec<String>,
    pub files: Option<IndexMap<String, PathBuf>>,
    pub sources: Option<Vec<String>>,
    pub exposed: Option<IndexMap<String, String>>,
    pub exposed_boot: Option<Vec<String>>,
    /// The order `files`, `sources`, `exposed` and `exposedBoot` were first set in: the order they are written in.
    pub order: Vec<&'static str>,
}

impl Default for Out {
    fn default() -> Out {
        Out::new()
    }
}

impl Out {
    pub fn new() -> Out {
        Out {
            entries: Map::new(),
            globals: IndexMap::new(),
            modules: IndexMap::new(),
            inits: IndexMap::new(),
            effects: IndexMap::new(),
            boot: IndexMap::new(),
            problems: Vec::new(),
            files: None,
            sources: None,
            exposed: None,
            exposed_boot: None,
            order: Vec::new(),
        }
    }

    pub fn touch(&mut self, key: &'static str) {
        if !self.order.contains(&key) {
            self.order.push(key);
        }
    }
}

pub struct QItem {
    pub id: String,
    pub decl: Decl,
}

/// What `visitLib` reads off a library file.
pub struct LibFacts {
    pub file: FileId,
    pub module: bool,
    pub imports: Vec<String>,
    pub acts: bool,
}

pub struct Translator {
    pub cfg: BuildConfig,
    pub root: PathBuf,
    pub options: Options,
    pub projects: Vec<(PathBuf, Options)>,
    pub store: Store,
    pub link: Option<Link>,
    pub out: Out,
    pub queue: VecDeque<QItem>,
    pub queued: HashSet<String>,
    pub translated: IndexSet<FileId>,
    pub library_known: IndexMap<PathBuf, LibFacts>,
    /// The files TypeScript's program holds: the roots and what they import, as resolved.
    pub program: HashSet<PathBuf>,
    pub moved_vars: HashSet<usize>,
    pub source_index: HashMap<FileId, usize>,
    pub shipped: HashSet<FileId>,
    /// The file whose code is being translated.
    pub cur: &'static File,
    pub errors_reported: HashSet<FileId>,
    /// Set by the parent of the expression about to be translated: the code only asks whether a built-in is there.
    pub probe: bool,
    /// Set by a call or `new`: the node a problem with its callee is reported at.
    pub used: Option<Span>,
    /// Local names that hold a built-in (`const intl = Intl as X`), by the path of the built-in.
    pub aliases: HashMap<String, String>,
    /// The names the libraries in effect declare, by the options and files they were read from.
    pub libs: HashMap<String, Rc<super::builtins::LibNames>>,
}

impl Translator {
    /// The names declared by the standard library and `@types/node` for the file being translated.
    pub fn lib_names(&mut self) -> Rc<super::builtins::LibNames> {
        // A library's files are read as programs of their own, with no standard library and no `@types`.
        if !self.program.contains(&self.cur.path) {
            return self.libs.entry(String::new()).or_default().clone();
        }
        let dir = self.cur.path.parent().unwrap_or(Path::new("/")).to_path_buf();
        let options = self.options_for(&self.cur.path).clone();
        let (ts_lib, node) = super::builtins::sources(&dir);
        let key = format!(
            "{:?}|{:?}|{:?}|{}|{ts_lib:?}|{node:?}",
            options.lib, options.target, options.types, options.no_lib
        );
        if let Some(n) = self.libs.get(&key) {
            return n.clone();
        }
        let n = Rc::new(super::builtins::lib_names(&options, ts_lib.as_deref(), node.as_deref()));
        self.libs.insert(key, n.clone());
        n
    }

    pub fn options_for(&self, file: &Path) -> &Options {
        self.projects
            .iter()
            .find(|(dir, _)| file.starts_with(dir))
            .map(|(_, o)| o)
            .unwrap_or(&self.options)
    }

    pub fn rel(&self, p: &Path) -> String {
        super::store::relative(&self.root, p)
    }

    /// `where(n)`: the file and line a node starts at.
    pub fn where_(&self, span: Span) -> String {
        format!("{}:{}", self.cur.rel, self.cur.line_of(span.start))
    }

    /// The first 80 UTF-16 units of a node's text, with runs of white space made one space.
    pub fn snippet(&self, span: Span) -> String {
        let text = &self.cur.text[span.start as usize..span.end as usize];
        let mut units = 0;
        let mut cut = text.len();
        for (i, c) in text.char_indices() {
            if units + c.len_utf16() > 80 {
                cut = i;
                break;
            }
            units += c.len_utf16();
        }
        let mut out = String::new();
        let mut gap = false;
        for c in text[..cut].chars() {
            if c.is_whitespace() {
                gap = true;
            } else {
                if gap {
                    out.push(' ');
                    gap = false;
                }
                out.push(c);
            }
        }
        if gap {
            out.push(' ');
        }
        out
    }

    /// Reaching what could not be translated fails the render, so it never passes for `undefined`.
    pub fn problem(&mut self, span: Span, what: &str) -> Value {
        let text = format!("{} {}: {}", self.where_(span), what, self.snippet(span));
        self.out.problems.push(text.clone());
        json!({"k": "untranslated", "what": text})
    }

    /// The id a declaration is known by: its file, its name and where it starts. Queued for translation the
    /// first time it is asked for.
    pub fn id_of(&mut self, decl: Decl) -> String {
        let file = self.store.get(decl.file);
        self.translated.insert(file.id);
        let name: String = match decl.kind {
            DeclKind::Function(f) => f.id.as_ref().map_or("default".into(), |i| i.name.to_string()),
            DeclKind::Class(c) => c.id.as_ref().map_or("default".into(), |i| i.name.to_string()),
            DeclKind::Var(d, _) => file.text
                [oxc_span::GetSpan::span(&d.id).start as usize..oxc_span::GetSpan::span(&d.id).end as usize]
                .to_string(),
            DeclKind::Binding { name, .. } => name.to_string(),
            DeclKind::Enum(e) => e.id.name.to_string(),
            DeclKind::ExportAssign(_) => "default".into(),
            DeclKind::Other(_) => "default".into(),
        };
        let id = format!("{}#{}@{}", file.rel, name, file.pos16(decl.start));
        if self.queued.insert(id.clone()) {
            self.queue.push_back(QItem { id: id.clone(), decl });
        }
        id
    }

    /// Where a function's or class's text is: its module in `sources`, and the UTF-8 byte range in it.
    pub fn src_of(&mut self, start: u32, end: u32) -> Value {
        let f = self.cur;
        let n = match self.source_index.get(&f.id) {
            Some(n) => *n,
            None => {
                let sources = self.out.sources.get_or_insert_with(Vec::new);
                sources.push(f.text.to_string());
                let n = sources.len() - 1;
                self.out.touch("sources");
                self.source_index.insert(f.id, n);
                n
            }
        };
        json!([n, start, end])
    }

    pub fn lit(&self, v: Value) -> Value {
        json!({"k": "lit", "v": v})
    }

    pub fn lit_str(&self, s: &str) -> Value {
        json!({"k": "lit", "v": s})
    }

    pub fn lit_num(&self, x: f64) -> Value {
        json!({"k": "lit", "v": num(x)})
    }
}

/// `{ k: 'var', n }`
pub fn var(n: &str) -> Value {
    json!({"k": "var", "n": n})
}

pub fn undef() -> Value {
    json!({"k": "undef"})
}

pub fn get_lit(o: Value, name: &str) -> Value {
    json!({"k": "get", "o": o, "p": {"k": "lit", "v": name}})
}
