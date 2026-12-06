//! The translated program, as the compiler writes it (`compiler/src/translate.ts`): every function, class
//! and module value the entry components reach, as trees of expressions and statements.

use indexmap::IndexMap;
use serde::Deserialize;
use std::cell::OnceCell;
use std::collections::HashMap;
use std::rc::Rc;

use super::value::{Layout, Resolved, V};

/// The layout of a scope, filled in by the loader (`resolve.rs`); empty means no scope is made there.
pub type Lay = OnceCell<Rc<Layout>>;

#[derive(Deserialize)]
pub struct Program {
    pub version: u32,
    pub entries: HashMap<String, String>,
    pub globals: HashMap<String, Global>,
    /// Each global's place among the interpreter's module values, given when the program is loaded.
    #[serde(skip)]
    pub global_index: HashMap<String, usize>,
    #[serde(default)]
    pub problems: Vec<String>,
    /// Module namespaces (`import * as m`, `import()`), by module: each export and the value it stands for.
    #[serde(default)]
    pub modules: HashMap<String, IndexMap<String, E>>,
    /// What evaluating a module runs, in order, the first time `import()` loads it.
    #[serde(default)]
    pub inits: HashMap<String, Vec<E>>,
    /// A statically imported module's top-level statements, run once before an entry that imports it is called.
    #[serde(default)]
    pub effects: HashMap<String, Vec<E>>,
    /// For each entry, the modules whose `effects` run before its first call, in evaluation order.
    #[serde(default)]
    pub boot: HashMap<String, Vec<String>>,
}

#[derive(Deserialize)]
pub struct Global {
    pub init: Option<E>,
    #[serde(rename = "fn")]
    pub func: Option<Rc<Func>>,
    pub cls: Option<Rc<Cls>>,
}

#[derive(Deserialize)]
pub struct Func {
    pub params: Vec<Param>,
    pub body: Vec<S>,
    #[serde(default)]
    pub arrow: bool,
    #[serde(default, rename = "async")]
    pub is_async: bool,
    #[serde(default)]
    pub gen: bool,
    /// Whether the function reads `arguments`, so the list is made only for one that does.
    #[serde(default)]
    pub args: bool,
    #[serde(skip)]
    pub layout: Lay,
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
    pub block: Option<Vec<S>>,
    #[serde(skip)]
    pub layout: Lay,
}

#[derive(Deserialize)]
pub struct Cls {
    pub ext: Option<E>,
    pub ctor: Option<Rc<Func>>,
    pub fields: Vec<Field>,
    pub methods: IndexMap<String, Rc<Func>>,
    pub getters: IndexMap<String, Rc<Func>>,
    pub statics: IndexMap<String, Rc<Func>>,
    #[serde(rename = "staticGetters")]
    pub static_getters: IndexMap<String, Rc<Func>>,
    #[serde(rename = "staticFields")]
    pub static_fields: Vec<Field>,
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
    pub member_decorators: Vec<MemberDecorators>,
    /// Legacy decorators of the class itself; one that returns a value replaces the class.
    #[serde(default)]
    pub decorators: Vec<E>,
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
    pub ds: Vec<E>,
}

#[derive(Deserialize)]
#[serde(tag = "k")]
pub enum Pat {
    #[serde(rename = "id")]
    Id {
        n: Rc<str>,
        #[serde(skip)]
        r: OnceCell<Resolved>,
    },
    #[serde(rename = "obj")]
    Obj { props: Vec<PatProp>, rest: Option<Rc<str>> },
    #[serde(rename = "arr")]
    Arr {
        items: Vec<Option<PatItem>>,
        rest: Option<Rc<str>>,
    },
    /// In a destructuring assignment, any assignable place: `[a[i], a[j]] = [a[j], a[i]]`.
    #[serde(rename = "target")]
    Target { t: Box<E> },
}

#[derive(Deserialize)]
pub struct PatProp {
    pub key: Rc<str>,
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
    pub body: Vec<S>,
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
        t: Vec<S>,
        e: Vec<S>,
        #[serde(skip)]
        lt: Lay,
        #[serde(skip)]
        le: Lay,
    },
    #[serde(rename = "block")]
    Block {
        body: Vec<S>,
        #[serde(skip)]
        l: Lay,
    },
    #[serde(rename = "for-of")]
    ForOf {
        pat: Pat,
        of: E,
        body: Vec<S>,
        #[serde(skip)]
        l: Lay,
    },
    #[serde(rename = "for-in")]
    ForIn {
        pat: Pat,
        of: E,
        body: Vec<S>,
        #[serde(skip)]
        l: Lay,
    },
    #[serde(rename = "for")]
    For {
        init: Vec<S>,
        c: E,
        step: E,
        body: Vec<S>,
        #[serde(skip)]
        lo: Lay,
        #[serde(skip)]
        lb: Lay,
    },
    #[serde(rename = "while")]
    While {
        c: E,
        body: Vec<S>,
        #[serde(skip)]
        l: Lay,
    },
    #[serde(rename = "do")]
    Do {
        c: E,
        body: Vec<S>,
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
        body: Vec<S>,
        param: Option<Pat>,
        handler: Option<Vec<S>>,
        fin: Option<Vec<S>>,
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
        cases: Vec<Case>,
        #[serde(skip)]
        l: Lay,
    },
    #[serde(rename = "label")]
    Label { label: String, body: Vec<S> },
}

#[derive(Deserialize)]
#[serde(tag = "k")]
pub enum E {
    #[serde(rename = "lit")]
    Lit {
        #[serde(default)]
        v: serde_json::Value,
        /// Data (an object or array) kept as its JSON text and parsed when first read: a program may carry
        /// large data, every language of a dictionary, that a render never touches.
        #[serde(default)]
        j: Option<String>,
        #[serde(skip)]
        cache: OnceCell<V>,
    },
    #[serde(rename = "undef")]
    Undef,
    #[serde(rename = "var")]
    Var {
        n: Rc<str>,
        #[serde(skip)]
        r: OnceCell<Resolved>,
    },
    #[serde(rename = "this")]
    This,
    #[serde(rename = "super")]
    Super,
    #[serde(rename = "global")]
    Global { n: String },
    #[serde(rename = "host")]
    Host { n: String },
    #[serde(rename = "react")]
    React { n: String },
    #[serde(rename = "ref")]
    Ref {
        id: String,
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
        a: Vec<E>,
        #[serde(default)]
        opt: bool,
        #[serde(default)]
        chain: bool,
    },
    #[serde(rename = "super-call")]
    SuperCall { a: Vec<E> },
    #[serde(rename = "new")]
    New { f: Box<E>, a: Vec<E> },
    #[serde(rename = "cond")]
    Cond { c: Box<E>, t: Box<E>, e: Box<E> },
    #[serde(rename = "un")]
    Un { op: String, a: Box<E> },
    #[serde(rename = "update")]
    Update { op: String, prefix: bool, t: Box<E> },
    #[serde(rename = "seq")]
    Seq { items: Vec<E> },
    #[serde(rename = "delete")]
    Delete { t: Box<E> },
    #[serde(rename = "assign")]
    Assign { op: String, t: Box<E>, v: Box<E> },
    #[serde(rename = "logic")]
    Logic { op: String, a: Box<E>, b: Box<E> },
    #[serde(rename = "bin")]
    Bin { op: String, a: Box<E>, b: Box<E> },
    #[serde(rename = "arr")]
    Arr { items: Vec<E> },
    #[serde(rename = "obj")]
    Obj { props: Vec<E> },
    #[serde(rename = "prop")]
    Prop { key: Box<E>, v: Box<E> },
    #[serde(rename = "getter")]
    Getter {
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
        props: Vec<E>,
        children: Vec<E>,
    },
    #[serde(rename = "regex")]
    Regex { src: String, flags: String },
    #[serde(rename = "tpl")]
    Tpl { parts: Vec<TplPart> },
    #[serde(rename = "await")]
    Await { v: Box<E> },
    #[serde(rename = "import")]
    Import { a: Vec<E>, ns: Option<Box<E>> },
    #[serde(rename = "ns")]
    Ns { id: String },
    #[serde(rename = "pattern")]
    Pattern { pat: Pat },
}
