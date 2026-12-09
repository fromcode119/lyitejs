//! React on the server, for translated components: elements, components with hooks, class components,
//! context, and the HTML React's `renderToString` writes for them.

use crate::logic::jstr::Str;
use minijinja::Value as Mj;
use std::cell::{Cell, RefCell};
use std::collections::HashMap;

use super::interp::{Ctl, Cx, Interp, R};
use super::ir::E;
use super::value::{Kind, Slot, O, V};
use crate::{escape, js_number, react};

const REACT_NAMES: &[&str] = &[
    "React",
    "React.Component",
    "React.PureComponent",
    "React.createElement",
    // What compiled JSX calls (`react/jsx-runtime`): the props arrive with their children, the key on its own.
    "React.jsx",
    "React.jsxs",
    "React.jsxDEV",
    "React.cloneElement",
    "React.createContext",
    "React.createRef",
    "React.forwardRef",
    "React.memo",
    "React.isValidElement",
    "React.startTransition",
    "React.createPortal",
    "React.Children",
    "React.Children.map",
    "React.Children.forEach",
    "React.Children.toArray",
    "React.Children.count",
    "React.Children.only",
    "React.useState",
    "React.useReducer",
    "React.useMemo",
    "React.useCallback",
    "React.useRef",
    "React.useContext",
    "React.useEffect",
    "React.useLayoutEffect",
    "React.useInsertionEffect",
    "React.useId",
    "React.useSyncExternalStore",
    "React.useTransition",
    "React.useDeferredValue",
    "React.useOptimistic",
    "React.useActionState",
    "React.useImperativeHandle",
    "React.useDebugValue",
    "React.use",
    "React.lazy",
    "React.setState",
    "React.forceUpdate",
    "React.noop",
    "React.dispatch",
    "React.flushSync",
    "React.renderToString",
    "React.renderToStaticMarkup",
];

/// The React release whose server rendering this follows, as `React.version` reports it.
const REACT_VERSION: &str = "19.0.0";

const SUSPENDED_OUTSIDE_BOUNDARY: &str = "A component suspended while responding to synchronous input. This will cause the UI to be replaced with a loading indicator. To fix, updates that suspend should be wrapped with startTransition.";

const VOID: &[&str] = &[
    "area", "base", "br", "col", "embed", "hr", "img", "input", "keygen", "link", "meta", "param", "source", "track",
    "wbr",
];

#[derive(Default)]
pub struct ReactState {
    symbols: RefCell<HashMap<String, V, foldhash::fast::RandomState>>,
    protos: RefCell<HashMap<&'static str, O, foldhash::fast::RandomState>>,
    /// Providers above the component being rendered: the context and its value.
    providers: RefCell<Vec<(O, V)>>,
    /// The value of the `<select>` being rendered, for its options.
    select: RefCell<Vec<Mj>>,
    last_text: Cell<bool>,
    /// Where the component being rendered sits in the tree, as React's server renderer numbers it for `useId`.
    tree: RefCell<TreeContext>,
    /// The `useId` calls the component being rendered has made.
    local_ids: Cell<u32>,
    /// What React 19 writes before the rendered tree rather than in place.
    hoisted: RefCell<Hoisted>,
    /// Open `<svg>`, `<picture>` and `<noscript>` elements around the one being rendered.
    in_svg: Cell<u32>,
    /// Open `<svg>` and `<math>` elements in any case (a browser lowercases a tag name, React does not): where a
    /// browser parses a `<script>` or `<style>` as markup.
    in_foreign: Cell<u32>,
    in_picture: Cell<u32>,
    in_noscript: Cell<u32>,
    /// The hooks of the function component being rendered, kept across the renders a state update during
    /// render starts.
    hooks: RefCell<Option<Hooks>>,
    /// The number the next component render's hooks get, so a dispatch knows whether its component is rendering.
    next_hooks: Cell<u64>,
    /// The promises a render suspended on (a `React.lazy` whose module is still loading, a `use` of a pending
    /// promise): when one has settled by the time the render's jobs have run, the render is taken again.
    suspended: RefCell<Vec<O>>,
}

/// One render of a function component: its hooks in call order, as React keeps them while the component renders
/// again for updates it scheduled during render (`renderWithHooksAgain`).
struct Hooks {
    id: u64,
    slots: Vec<Hook>,
    index: usize,
    /// Renders after the first, against React's limit.
    renders: u32,
    updated: bool,
}

enum Hook {
    /// A slot taken while its initial value is computed (a hook called inside an initialiser comes after it).
    Pending,
    State {
        value: V,
        queue: Vec<V>,
        dispatch: V,
    },
    Ref(V),
    Memo {
        value: V,
        deps: V,
    },
}

/// React's `RE_RENDER_LIMIT`.
const RE_RENDER_LIMIT: u32 = 25;

/// A position in the tree, as React's server renderer encodes it (`ReactFizzTreeContext`): each array of children
/// adds the child's index, in as many bits as the array's length needs, above a leading 1; bits that no longer fit
/// in 30 are moved to `overflow`, written in base 32.
#[derive(Clone)]
pub struct TreeContext {
    id: u32,
    overflow: String,
}

impl Default for TreeContext {
    fn default() -> Self {
        TreeContext {
            id: 1,
            overflow: String::new(),
        }
    }
}

impl TreeContext {
    fn bits(n: u32) -> u32 {
        32 - n.leading_zeros()
    }

    /// The context of child `index` of `total`.
    fn push(&self, total: u32, index: u32) -> TreeContext {
        let mut base_length = Self::bits(self.id) - 1;
        let mut base_id = self.id & !(1u32 << base_length);
        let slot = index + 1;
        let length = Self::bits(total) + base_length;
        if length > 30 {
            let overflow_bits = base_length - (base_length % 5);
            let moved = radix32(base_id & ((1u32 << overflow_bits) - 1));
            base_id >>= overflow_bits;
            base_length -= overflow_bits;
            return TreeContext {
                id: (1u32 << (Self::bits(total) + base_length)) | (slot << base_length) | base_id,
                overflow: format!("{moved}{}", self.overflow),
            };
        }
        TreeContext {
            id: (1u32 << length) | (slot << base_length) | base_id,
            overflow: self.overflow.clone(),
        }
    }

    /// The id `useId` writes here: the position without its leading bit, in base 32.
    fn tree_id(&self) -> String {
        let id = self.id & !(1u32 << (Self::bits(self.id) - 1));
        format!("{}{}", radix32(id), self.overflow)
    }
}

/// How `useId` writes an id: 0 is React 19.0's (`:R1:`), 1 is 19.1's (`«R1»`), 2 is 19.2's and later (`_R_1_`).
static ID_STYLE: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);

/// Sets how `useId` writes ids to the way the React the app was built with does (`"19.1.0"`). A version that is not
/// read leaves it as it was.
pub fn set_react_version(version: &str) {
    let mut parts = version.split('.').map(|p| p.parse::<u32>().ok());
    if let (Some(Some(major)), Some(Some(minor))) = (parts.next(), parts.next()) {
        let style = match (major, minor) {
            (19, 0) | (..=18, _) => 0,
            (19, 1) => 1,
            _ => 2,
        };
        ID_STYLE.store(style, std::sync::atomic::Ordering::Relaxed);
    }
}

/// `n.toString(32)`.
fn radix32(mut n: u32) -> String {
    const DIGITS: &[u8] = b"0123456789abcdefghijklmnopqrstuv";
    if n == 0 {
        return "0".into();
    }
    let mut out = Vec::new();
    while n > 0 {
        out.push(DIGITS[(n % 32) as usize]);
        n /= 32;
    }
    out.reverse();
    String::from_utf8(out).unwrap_or_default()
}

/// React 19's hoistables and resources, flushed in the order its `writePreamble` uses.
#[derive(Default)]
pub struct Hoisted {
    charset: String,
    viewport: String,
    /// Image preloads: the tag of each, and which have been queued as high priority or bulk.
    images: Vec<String>,
    high: Vec<usize>,
    bulk: Vec<usize>,
    /// Bulk preloads a later image may still promote to high priority, by resource key.
    promotable: HashMap<String, usize>,
    seen_images: std::collections::HashSet<String>,
    hoistable: String,
}

impl ReactState {
    pub fn reset(&self) {
        self.providers.borrow_mut().clear();
        self.select.borrow_mut().clear();
        self.last_text.set(false);
        self.in_svg.set(0);
        self.in_foreign.set(0);
        self.in_picture.set(0);
        self.in_noscript.set(0);
        self.hooks.borrow_mut().take();
        self.suspended.borrow_mut().clear();
    }

    /// Whether a promise the render suspended on has settled since: rendering again would show what it stands for.
    pub fn suspension_settled(&self) -> bool {
        self.suspended
            .borrow()
            .iter()
            .any(|p| matches!(&p.0.borrow().kind, Kind::Promise(s) if s.settled().is_some()))
    }

    pub fn trace(&self, out: &mut Vec<V>) {
        out.extend(self.symbols.borrow().values().cloned());
        out.extend(self.protos.borrow().values().map(|o| V::Obj(o.clone())));
        for (o, v) in self.providers.borrow().iter() {
            out.push(V::Obj(o.clone()));
            out.push(v.clone());
        }
    }
}

impl Hoisted {
    fn preamble(&self) -> String {
        let mut out = String::new();
        out.push_str(&self.charset);
        out.push_str(&self.viewport);
        let mut written = vec![false; self.images.len()];
        for &i in self.high.iter().chain(self.bulk.iter()) {
            if !written[i] {
                written[i] = true;
                out.push_str(&self.images[i]);
            }
        }
        out.push_str(&self.hoistable);
        out
    }
}

fn react_name(n: &str) -> Option<&'static str> {
    REACT_NAMES.iter().copied().find(|x| *x == n)
}

impl<'p> Interp<'p> {
    /// `Symbol.for(name)`: the same symbol every time for the same name.
    pub fn registered_symbol(&self, name: &str) -> V {
        if let Some(v) = self.react.symbols.borrow().get(name) {
            return v.clone();
        }
        let v = V::Obj(O::new(Kind::Symbol(Str::from(name)), None));
        self.react.symbols.borrow_mut().insert(name.to_string(), v.clone());
        v
    }

    pub fn react_value(&self, n: &str) -> V {
        match n {
            "*" | "default" => V::Obj(self.react_namespace()),
            "Fragment" => self.registered_symbol("react.fragment"),
            "StrictMode" => self.registered_symbol("react.strict_mode"),
            "Suspense" => self.registered_symbol("react.suspense"),
            "Profiler" => self.registered_symbol("react.profiler"),
            "version" => V::str(REACT_VERSION),
            "Children" => V::Obj(self.cached_proto("React.Children", |c| {
                for name in REACT_NAMES {
                    if let Some(m) = name.strip_prefix("React.Children.") {
                        c.set_own(m, self.native(name));
                    }
                }
            })),
            other => match react_name(&format!("React.{other}")) {
                Some(full) => self.native(full),
                None => V::Undef,
            },
        }
    }

    /// React's module as a program sees it, the same object however it is reached (`import * as React`, the
    /// default import, a CommonJS `require`, a spread of it): every export an own property, so code that copies
    /// or enumerates it (`{ ...React }`, a bundler's re-export) finds them all.
    fn react_namespace(&self) -> O {
        self.cached_proto("React.namespace", |ns| {
            for name in REACT_NAMES {
                let Some(m) = name.strip_prefix("React.") else {
                    continue;
                };
                if !m.contains('.') && !matches!(m, "setState" | "forceUpdate" | "noop" | "dispatch") {
                    ns.set_own(m, self.react_value(m));
                }
            }
            for m in ["Fragment", "StrictMode", "Suspense", "Profiler", "version"] {
                ns.set_own(m, self.react_value(m));
            }
        })
    }

    pub fn react_static(&self, n: &'static str, key: &str) -> R<Option<V>> {
        match (n, key) {
            ("React", _) => Ok(Some(self.react_value(key))),
            ("React.Children", m) => Ok(react_name(&format!("React.Children.{m}")).map(|f| self.native(f))),
            ("React.Component" | "React.PureComponent", "prototype") => Ok(Some(V::Obj(self.component_proto(n)))),
            _ => Ok(None),
        }
    }

    /// A prototype built once per render, the same object every time it is asked for.
    pub fn cached_proto(&self, n: &'static str, init: impl FnOnce(&O)) -> O {
        if let Some(p) = self.react.protos.borrow().get(n) {
            return p.clone();
        }
        let p = O::new(Kind::Plain, None);
        init(&p);
        self.react.protos.borrow_mut().insert(n, p.clone());
        p
    }

    fn component_proto(&self, n: &'static str) -> O {
        if let Some(p) = self.react.protos.borrow().get(n) {
            return p.clone();
        }
        let p = O::new(Kind::Plain, None);
        p.set_own("isReactComponent", V::Obj(O::new(Kind::Plain, None)));
        if n == "React.PureComponent" {
            p.set_own("isPureReactComponent", V::Bool(true));
        }
        p.set_own("setState", self.native("React.setState"));
        p.set_own("forceUpdate", self.native("React.noop"));
        self.react.protos.borrow_mut().insert(n, p.clone());
        p
    }

    pub fn init_react_instance(&self, n: &'static str, inst: &V, args: &[V]) -> R<()> {
        match n {
            "React.Component" | "React.PureComponent" => {
                let a = |i: usize| args.get(i).cloned().unwrap_or(V::Undef);
                self.define(inst, "props", a(0));
                self.define(inst, "context", a(1));
                self.define(inst, "refs", V::Obj(O::new(Kind::Plain, None)));
                self.define(inst, "updater", V::Null);
                Ok(())
            }
            _ => self.unsupported(format!("a class that extends {n}")),
        }
    }

    pub fn construct_react_native(&self, n: &'static str, args: &[V]) -> R<Option<V>> {
        match n {
            "React.Component" | "React.PureComponent" => {
                let inst = V::Obj(O::new(Kind::Plain, Some(self.component_proto(n))));
                self.init_react_instance(n, &inst, args)?;
                Ok(Some(inst))
            }
            _ => Ok(None),
        }
    }

    // ---- elements ----------------------------------------------------------------------------------------------
    fn make_element(&self, ty: V, props: O, key: V) -> V {
        let el = O::new(Kind::Element, None);
        el.set_own("$$typeof", self.registered_symbol("react.transitional.element"));
        el.set_own("type", ty);
        el.set_own("key", key);
        el.set_own(
            "ref",
            props
                .own("ref")
                .and_then(|s| if let Slot::Data(v) = s { Some(v) } else { None })
                .unwrap_or(V::Null),
        );
        el.set_own("props", V::Obj(props));
        el.0.borrow_mut().set_frozen(true);
        V::Obj(el)
    }

    fn with_children(&self, props: &O, children: Vec<V>) {
        match children.len() {
            0 => {}
            1 => props.set_own("children", children.into_iter().next().unwrap()),
            _ => props.set_own("children", self.array(children)),
        }
    }

    /// Class components still get `defaultProps` for props left undefined.
    fn default_props(&self, ty: &V, props: &O) -> R<()> {
        if !matches!(
            ty.obj().map(|o| matches!(o.0.borrow().kind, Kind::Class(_))),
            Some(true)
        ) {
            return Ok(());
        }
        let defaults = self.get_str(ty, "defaultProps")?;
        if let V::Obj(d) = &defaults {
            for k in d.keys() {
                let cur = props.own(&k);
                if matches!(cur, None | Some(Slot::Data(V::Undef))) {
                    props.set_own(&k, self.get_str(&defaults, &k)?);
                }
            }
        }
        Ok(())
    }

    /// A JSX element: `<Type {...props} key=…>children</Type>`.
    pub fn element(&self, ty: &E, props: &[E], children: &[E], cx: &Cx) -> R<V> {
        let ty = self.eval(ty, cx)?;
        let p = O::new(Kind::Plain, None);
        let mut key = V::Null;
        for item in props {
            match item {
                E::Prop { key: k, v } => {
                    let k = self.key(&self.eval(k, cx)?)?;
                    let value = self.eval(v, cx)?;
                    self.element_prop(&p, &mut key, &k, value)?;
                }
                E::Spread { v } => {
                    let src = self.eval(v, cx)?;
                    self.element_spread(&p, &mut key, &src)?;
                }
                _ => return self.unsupported("JSX attribute"),
            }
        }
        let kids = self.args(children, cx)?;
        self.element_made(ty, p, key, kids)
    }

    /// One attribute of an element being made: `key` is the element's key, every other name a prop.
    pub(crate) fn element_prop(&self, props: &O, key: &mut V, name: &str, value: V) -> R<()> {
        if name == "key" {
            *key = if matches!(value, V::Undef) {
                V::Null
            } else {
                V::Str(self.to_str(&value)?)
            };
        } else {
            props.set_own(name, value);
        }
        Ok(())
    }

    /// `{...src}` among the attributes of an element being made.
    pub(crate) fn element_spread(&self, props: &O, key: &mut V, src: &V) -> R<()> {
        if let V::Obj(s) = src {
            for k in s.keys() {
                let value = self.get_str(src, &k)?;
                self.element_prop(props, key, &k, value)?;
            }
        }
        Ok(())
    }

    /// The element, once its type, attributes and children are known.
    pub(crate) fn element_made(&self, ty: V, props: O, key: V, kids: Vec<V>) -> R<V> {
        self.with_children(&props, kids);
        self.default_props(&ty, &props)?;
        Ok(self.make_element(ty, props, key))
    }

    fn element_parts(&self, el: &V) -> Option<(V, V)> {
        let o = el.obj()?;
        if !matches!(o.0.borrow().kind, Kind::Element) {
            return None;
        }
        let ty = match o.own("type") {
            Some(Slot::Data(v)) => v,
            _ => V::Undef,
        };
        let props = match o.own("props") {
            Some(Slot::Data(v)) => v,
            _ => V::Undef,
        };
        Some((ty, props))
    }

    /// What an iterable child yields, as React walks it: its `Symbol.iterator`, or else the `'@@iterator'`
    /// method older code defines. `None` for an object that is neither.
    fn child_items(&self, node: &V) -> R<Option<Vec<V>>> {
        if self.has(node, "@@Symbol.iterator") {
            return Ok(Some(self.iterate(node)?));
        }
        let legacy = self.get_str(node, "@@iterator")?;
        if legacy.type_of() != "function" {
            return Ok(None);
        }
        let iterable = O::new(Kind::Plain, None);
        iterable.set_own(
            "@@Symbol.iterator",
            V::Obj(O::new(Kind::Bound(Box::new((legacy, node.clone(), Vec::new()))), None)),
        );
        Ok(Some(self.iterate(&V::Obj(iterable))?))
    }

    fn flatten_children(&self, v: &V, out: &mut Vec<V>) -> R<()> {
        match v {
            V::Obj(o) if o.is_array() => {
                for item in self.iterate(v)? {
                    self.flatten_children(&item, out)?;
                }
            }
            V::Obj(o) if !matches!(o.0.borrow().kind, Kind::Element) && v.type_of() == "object" => {
                match self.child_items(v)? {
                    Some(items) => {
                        for item in items {
                            self.flatten_children(&item, out)?;
                        }
                    }
                    None => out.push(v.clone()),
                }
            }
            V::Undef | V::Bool(_) => out.push(V::Null),
            other => out.push(other.clone()),
        }
        Ok(())
    }

    pub fn react_native(&self, name: &'static str, this: &V, args: &[V]) -> R<V> {
        let a = |i: usize| args.get(i).cloned().unwrap_or(V::Undef);
        Ok(match name {
            "React.createElement" => {
                let ty = a(0);
                let p = O::new(Kind::Plain, None);
                let mut key = V::Null;
                let config = a(1);
                if let V::Obj(c) = &config {
                    for k in c.keys() {
                        let value = self.get_str(&config, &k)?;
                        match &*k {
                            "key" => {
                                key = if matches!(value, V::Undef) {
                                    V::Null
                                } else {
                                    V::Str(self.to_str(&value)?)
                                }
                            }
                            "__self" | "__source" => {}
                            _ => p.set_own(&k, value),
                        }
                    }
                }
                self.with_children(&p, args.iter().skip(2).cloned().collect());
                self.default_props(&ty, &p)?;
                self.make_element(ty, p, key)
            }
            "React.jsx" | "React.jsxs" | "React.jsxDEV" => {
                let ty = a(0);
                let p = O::new(Kind::Plain, None);
                let config = a(1);
                // The key passed on its own; a `key` among spread props is used only without one, as React does.
                let mut key = match a(2) {
                    V::Undef => V::Null,
                    k => V::Str(self.to_str(&k)?),
                };
                if let V::Obj(c) = &config {
                    for k in c.keys() {
                        let value = self.get_str(&config, &k)?;
                        if &*k == "key" {
                            if matches!(key, V::Null) && !matches!(value, V::Undef) {
                                key = V::Str(self.to_str(&value)?);
                            }
                        } else {
                            p.set_own(&k, value);
                        }
                    }
                }
                self.default_props(&ty, &p)?;
                self.make_element(ty, p, key)
            }
            "React.cloneElement" => {
                // React clones any object it is given, element or not; only `null` and `undefined` are refused.
                let (ty, old) = match self.element_parts(&a(0)) {
                    Some(parts) => parts,
                    None if a(0).is_nullish() => {
                        let what = if matches!(a(0), V::Null) { "null" } else { "undefined" };
                        return Err(Ctl::Throw(self.error(
                            "Error",
                            &format!("The argument must be a React element, but you passed {what}."),
                        )));
                    }
                    None => (self.get_str(&a(0), "type")?, self.get_str(&a(0), "props")?),
                };
                let p = O::new(Kind::Plain, None);
                if let V::Obj(_) = &old {
                    self.copy_props(&old, &p)?;
                }
                let mut key = self.get_str(&a(0), "key")?;
                let config = a(1);
                if let V::Obj(c) = &config {
                    for k in c.keys() {
                        let value = self.get_str(&config, &k)?;
                        match &*k {
                            "key" => {
                                if !matches!(value, V::Undef) {
                                    key = V::Str(self.to_str(&value)?);
                                }
                            }
                            "__self" | "__source" => {}
                            _ => p.set_own(&k, value),
                        }
                    }
                }
                if args.len() > 2 {
                    self.with_children(&p, args.iter().skip(2).cloned().collect());
                }
                self.make_element(ty, p, key)
            }
            "React.renderToString" | "React.renderToStaticMarkup" => {
                if name == "React.renderToStaticMarkup" {
                    return self.unsupported("renderToStaticMarkup");
                }
                // A render of its own: nothing from the render around it (providers, text runs) leaks in.
                let providers = std::mem::take(&mut *self.react.providers.borrow_mut());
                let select = std::mem::take(&mut *self.react.select.borrow_mut());
                let last = self.react.last_text.get();
                let hoisted = std::mem::take(&mut *self.react.hoisted.borrow_mut());
                let scopes = (
                    self.react.in_svg.replace(0),
                    self.react.in_picture.replace(0),
                    self.react.in_noscript.replace(0),
                    self.react.in_foreign.replace(0),
                );
                let html = self.render_to_string(&a(0));
                *self.react.hoisted.borrow_mut() = hoisted;
                self.react.in_svg.set(scopes.0);
                self.react.in_picture.set(scopes.1);
                self.react.in_noscript.set(scopes.2);
                self.react.in_foreign.set(scopes.3);
                // A component that suspends outside any Suspense boundary: React's own error.
                let html = match html {
                    Err(Ctl::Throw(e)) if self.is_suspension(&e) => {
                        Err(Ctl::Throw(self.error("Error", SUSPENDED_OUTSIDE_BOUNDARY)))
                    }
                    other => other,
                };
                *self.react.providers.borrow_mut() = providers;
                *self.react.select.borrow_mut() = select;
                self.react.last_text.set(last);
                V::Str(Str::from(html?))
            }
            "React.isValidElement" => V::Bool(self.element_parts(&a(0)).is_some()),
            "React.createContext" => {
                let ctx = O::new(Kind::Context, None);
                ctx.set_own("$$typeof", self.registered_symbol("react.context"));
                ctx.set_own("_currentValue", a(0));
                ctx.set_own("Provider", V::Obj(ctx.clone()));
                let consumer = O::new(Kind::Plain, None);
                consumer.set_own("$$typeof", self.registered_symbol("react.consumer"));
                consumer.set_own("_context", V::Obj(ctx.clone()));
                ctx.set_own("Consumer", V::Obj(consumer));
                V::Obj(ctx)
            }
            "React.createRef" => {
                let r = O::new(Kind::Plain, None);
                r.set_own("current", V::Null);
                V::Obj(r)
            }
            "React.forwardRef" => {
                let o = O::new(Kind::Plain, None);
                o.set_own("$$typeof", self.registered_symbol("react.forward_ref"));
                o.set_own("render", a(0));
                V::Obj(o)
            }
            "React.memo" => {
                let o = O::new(Kind::Plain, None);
                o.set_own("$$typeof", self.registered_symbol("react.memo"));
                o.set_own("type", a(0));
                o.set_own("compare", if a(1).is_nullish() { V::Null } else { a(1) });
                V::Obj(o)
            }
            "React.lazy" => {
                let payload = O::new(Kind::Plain, None);
                payload.set_own("_status", V::Num(-1.0));
                payload.set_own("_result", a(0));
                let o = O::new(Kind::Plain, None);
                o.set_own("$$typeof", self.registered_symbol("react.lazy"));
                o.set_own("_payload", V::Obj(payload));
                V::Obj(o)
            }
            "React.createPortal" => {
                let o = O::new(Kind::Plain, None);
                o.set_own("$$typeof", self.registered_symbol("react.portal"));
                o.set_own("children", a(0));
                V::Obj(o)
            }
            "React.startTransition" | "React.flushSync" => {
                self.call(&a(0), V::Undef, vec![])?;
                V::Undef
            }
            "React.Children.map" | "React.Children.forEach" | "React.Children.toArray" | "React.Children.count" => {
                let children = a(0);
                if children.is_nullish() && name == "React.Children.map" {
                    return Ok(children);
                }
                let mut flat = Vec::new();
                if !children.is_nullish() {
                    self.flatten_children(&children, &mut flat)?;
                } else if name == "React.Children.count" {
                    return Ok(V::Num(0.0));
                }
                match name {
                    "React.Children.count" => V::Num(flat.len() as f64),
                    "React.Children.toArray" => self.array(flat.into_iter().filter(|v| !v.is_nullish()).collect()),
                    _ => {
                        let mut out = Vec::new();
                        for (i, c) in flat.into_iter().enumerate() {
                            let r = self.call(&a(1), a(2), vec![c, V::Num(i as f64)])?;
                            if name == "React.Children.map" {
                                self.flatten_children(&r, &mut out)?;
                            }
                        }
                        if name == "React.Children.forEach" {
                            V::Undef
                        } else {
                            self.array(out.into_iter().filter(|v| !v.is_nullish()).collect())
                        }
                    }
                }
            }
            "React.Children.only" => {
                if self.element_parts(&a(0)).is_none() {
                    return Err(Ctl::Throw(self.error(
                        "Error",
                        "React.Children.only expected to receive a single React element child.",
                    )));
                }
                a(0)
            }
            "React.useState" | "React.useReducer" if self.react.hooks.borrow().is_some() => {
                self.state_hook(name, args)?
            }
            "React.useRef" if self.react.hooks.borrow().is_some() => {
                let i = self.hook_index();
                let found = self.with_hook(i, |h| match h {
                    Hook::Ref(r) => Some(r.clone()),
                    _ => None,
                });
                match found {
                    Some(r) => r,
                    None => {
                        let r = O::new(Kind::Plain, None);
                        r.set_own("current", a(0));
                        self.set_hook(i, Hook::Ref(V::Obj(r.clone())));
                        V::Obj(r)
                    }
                }
            }
            "React.useMemo" | "React.useCallback" if self.react.hooks.borrow().is_some() => {
                let i = self.hook_index();
                let deps = a(1);
                let kept = self.with_hook(i, |h| match h {
                    Hook::Memo { value, deps: prev } => Some((value.clone(), prev.clone())),
                    _ => None,
                });
                if let Some((value, prev)) = kept {
                    if self.same_deps(&prev, &deps)? {
                        return Ok(value);
                    }
                }
                self.set_hook(i, Hook::Pending);
                let value = if name == "React.useMemo" {
                    self.call(&a(0), V::Undef, vec![])?
                } else {
                    a(0)
                };
                self.set_hook(
                    i,
                    Hook::Memo {
                        value: value.clone(),
                        deps,
                    },
                );
                value
            }
            "React.dispatch" => {
                self.dispatch(this, a(0))?;
                V::Undef
            }
            "React.useState" | "React.useReducer" => {
                let init = if name == "React.useState" {
                    a(0)
                } else if args.len() > 2 {
                    self.call(&a(2), V::Undef, vec![a(1)])?
                } else {
                    a(1)
                };
                let value = if name == "React.useState" && init.type_of() == "function" {
                    self.call(&init, V::Undef, vec![])?
                } else {
                    init
                };
                self.array(vec![value, self.native("React.noop")])
            }
            "React.useMemo" => self.call(&a(0), V::Undef, vec![])?,
            "React.useCallback" => a(0),
            "React.useRef" => {
                let r = O::new(Kind::Plain, None);
                r.set_own("current", a(0));
                V::Obj(r)
            }
            "React.useContext" | "React.use" => match &a(0) {
                V::Obj(o) if matches!(o.0.borrow().kind, Kind::Context) => self.context_value(o),
                V::Obj(o) if name == "React.use" && matches!(o.0.borrow().kind, Kind::Promise(_)) => {
                    let state = match &o.0.borrow().kind {
                        Kind::Promise(p) => p.settled(),
                        _ => None,
                    };
                    match state {
                        Some(Ok(v)) => v,
                        Some(Err(e)) => return Err(Ctl::Throw(e)),
                        None => {
                            self.react.suspended.borrow_mut().push(o.clone());
                            return self.suspend();
                        }
                    }
                }
                _ => return self.unsupported("use() of something other than a context"),
            },
            "React.useEffect"
            | "React.useLayoutEffect"
            | "React.useInsertionEffect"
            | "React.useImperativeHandle"
            | "React.useDebugValue"
            | "React.noop"
            | "React.forceUpdate" => V::Undef,
            "React.useId" => {
                // React 19.0: `:R<position>:`, and `H<n>` after it for the component's second and later ids.
                let n = self.react.local_ids.get();
                self.react.local_ids.set(n + 1);
                let (open, close) = match ID_STYLE.load(std::sync::atomic::Ordering::Relaxed) {
                    1 => ("«R", "»"),
                    2 => ("_R_", "_"),
                    _ => (":R", ":"),
                };
                let mut id = format!("{open}{}", self.react.tree.borrow().tree_id());
                if n > 0 {
                    id.push('H');
                    id.push_str(&radix32(n));
                }
                id.push_str(close);
                V::Str(Str::from(id))
            }
            "React.useSyncExternalStore" => {
                let get = if a(2).is_nullish() { a(1) } else { a(2) };
                self.call(&get, V::Undef, vec![])?
            }
            "React.useTransition" => self.array(vec![V::Bool(false), self.native("React.startTransition")]),
            "React.useDeferredValue" => a(0),
            "React.useOptimistic" => self.array(vec![a(0), self.native("React.noop")]),
            "React.useActionState" => self.array(vec![a(1), self.native("React.noop"), V::Bool(false)]),
            "React.setState" => {
                // Only `componentWillMount` can reach this while rendering on the server: the update applies at once.
                let state = self.get_str(this, "state")?;
                let props = self.get_str(this, "props")?;
                let partial = if a(0).type_of() == "function" {
                    self.call(&a(0), this.clone(), vec![state.clone(), props])?
                } else {
                    a(0)
                };
                if !partial.is_nullish() {
                    let next = O::new(Kind::Plain, None);
                    self.copy_props(&state, &next)?;
                    self.copy_props(&partial, &next)?;
                    self.set(this, "state", V::Obj(next))?;
                }
                V::Undef
            }
            // The older way to extend it, which libraries compiled to ES5 use: `Component.call(this, props, context)`.
            "React.Component" | "React.PureComponent" if matches!(this, V::Obj(_)) => {
                self.init_react_instance(name, this, args)?;
                V::Undef
            }
            "React" | "React.Children" | "React.Component" | "React.PureComponent" => {
                return self.type_error(format!("{name} is not a function"))
            }
            _ => return self.unsupported(format!("{name}()")),
        })
    }

    // ---- hooks that keep state across renders ------------------------------------------------------------------
    /// The next hook of the component being rendered.
    fn hook_index(&self) -> usize {
        let mut h = self.react.hooks.borrow_mut();
        let Some(h) = h.as_mut() else { return 0 };
        h.index += 1;
        h.index - 1
    }

    fn with_hook<T>(&self, i: usize, f: impl FnOnce(&mut Hook) -> Option<T>) -> Option<T> {
        self.react.hooks.borrow_mut().as_mut()?.slots.get_mut(i).and_then(f)
    }

    fn set_hook(&self, i: usize, hook: Hook) {
        if let Some(h) = self.react.hooks.borrow_mut().as_mut() {
            if i < h.slots.len() {
                h.slots[i] = hook;
            } else {
                h.slots.resize_with(i, || Hook::Pending);
                h.slots.push(hook);
            }
        }
    }

    /// `useState` and `useReducer`: the state the component has, with the updates it dispatched during its last
    /// render applied, as React's server renderer applies them when it renders the component again.
    fn state_hook(&self, name: &str, args: &[V]) -> R<V> {
        let a = |i: usize| args.get(i).cloned().unwrap_or(V::Undef);
        let i = self.hook_index();
        let kept = self.with_hook(i, |h| match h {
            Hook::State { value, queue, dispatch } => Some((value.clone(), std::mem::take(queue), dispatch.clone())),
            _ => None,
        });
        if let Some((mut value, queue, dispatch)) = kept {
            for action in queue {
                value = if name == "React.useReducer" {
                    self.call(&a(0), V::Undef, vec![value, action])?
                } else if action.type_of() == "function" {
                    self.call(&action, V::Undef, vec![value])?
                } else {
                    action
                };
            }
            let state = value.clone();
            self.with_hook(i, |h| match h {
                Hook::State { value, .. } => {
                    *value = state;
                    Some(())
                }
                _ => None,
            });
            return Ok(self.array(vec![value, dispatch]));
        }
        self.set_hook(i, Hook::Pending);
        let init = if name == "React.useState" {
            a(0)
        } else if args.len() > 2 {
            self.call(&a(2), V::Undef, vec![a(1)])?
        } else {
            a(1)
        };
        let value = if name == "React.useState" && init.type_of() == "function" {
            self.call(&init, V::Undef, vec![])?
        } else {
            init
        };
        let id = self.react.hooks.borrow().as_ref().map_or(0, |h| h.id);
        let code = (id % (1 << 36)) as f64 * 65536.0 + (i % 65536) as f64;
        let dispatch = V::Obj(O::new(Kind::Native("React.dispatch", Some(V::Num(code))), None));
        self.set_hook(
            i,
            Hook::State {
                value: value.clone(),
                queue: Vec::new(),
                dispatch: dispatch.clone(),
            },
        );
        Ok(self.array(vec![value, dispatch]))
    }

    /// A `setState` or `dispatch`: while its own component renders, the update is queued and the component renders
    /// again; at any other time the server ignores it, as React's does.
    fn dispatch(&self, target: &V, action: V) -> R<()> {
        let V::Num(code) = target else { return Ok(()) };
        let (id, i) = ((code / 65536.0).floor() as u64, (code % 65536.0) as usize);
        let mut hooks = self.react.hooks.borrow_mut();
        let Some(h) = hooks.as_mut() else { return Ok(()) };
        if h.renders >= RE_RENDER_LIMIT {
            drop(hooks);
            return Err(Ctl::Throw(self.error(
                "Error",
                "Too many re-renders. React limits the number of renders to prevent an infinite loop.",
            )));
        }
        if h.id % (1 << 36) != id {
            return Ok(());
        }
        if let Some(Hook::State { queue, .. }) = h.slots.get_mut(i) {
            queue.push(action);
            h.updated = true;
        }
        Ok(())
    }

    /// Whether a memoised value's dependencies are unchanged (`Object.is` on each), as React compares them.
    fn same_deps(&self, prev: &V, next: &V) -> R<bool> {
        let (Some(p), Some(n)) = (prev.obj(), next.obj()) else {
            return Ok(false);
        };
        if !p.is_array() || !n.is_array() {
            return Ok(false);
        }
        let (p, n) = (self.iterate(prev)?, self.iterate(next)?);
        Ok(p.iter().zip(n.iter()).all(|(a, b)| match (a, b) {
            (V::Num(x), V::Num(y)) => {
                (x.is_nan() && y.is_nan()) || (x == y && x.is_sign_negative() == y.is_sign_negative())
            }
            _ => super::value::strict_eq(a, b),
        }))
    }

    /// Calls a function component, and again for as long as it schedules state updates during its own render.
    fn call_component(&self, f: &V, args: Vec<V>) -> R<V> {
        let id = self.react.next_hooks.get() + 1;
        self.react.next_hooks.set(id);
        let outer = self.react.hooks.replace(Some(Hooks {
            id,
            slots: Vec::new(),
            index: 0,
            renders: 0,
            updated: false,
        }));
        let result = loop {
            self.react.local_ids.set(0);
            let r = self.call(f, V::Undef, args.clone());
            let again = match self.react.hooks.borrow_mut().as_mut() {
                Some(h) if h.updated && r.is_ok() => {
                    h.updated = false;
                    h.index = 0;
                    h.renders += 1;
                    true
                }
                _ => false,
            };
            if !again {
                break r;
            }
        };
        *self.react.hooks.borrow_mut() = outer;
        result
    }

    fn context_value(&self, ctx: &O) -> V {
        for (c, v) in self.react.providers.borrow().iter().rev() {
            if c.ptr_eq(ctx) {
                return v.clone();
            }
        }
        match ctx.own("_currentValue") {
            Some(Slot::Data(v)) => v,
            _ => V::Undef,
        }
    }

    // ---- HTML ----------------------------------------------------------------------------------------------------
    /// The HTML `renderToString` writes for a node.
    pub fn render_to_string(&self, node: &V) -> R<String> {
        self.react.last_text.set(false);
        *self.react.hoisted.borrow_mut() = Hoisted::default();
        let mut out = String::new();
        let outer = self.react.tree.replace(TreeContext::default());
        let r = self.render_node(node, &mut out);
        *self.react.tree.borrow_mut() = outer;
        r?;
        let mut html = self.react.hoisted.borrow().preamble();
        html.push_str(&out);
        Ok(html)
    }

    /// `<title>`, `<meta>`, `<link>` and images' preloads, as React 19 writes them before the tree. Returns
    /// true when the element was taken out of its place.
    fn hoist(&self, tag: &str, props: &V, attrs: &Mj, out: &mut String) -> R<bool> {
        let in_svg = self.react.in_svg.get() > 0;
        let in_noscript = self.react.in_noscript.get() > 0;
        let item_prop = !self.get_str(props, "itemProp")?.is_nullish();
        let separator = |out: &mut String| {
            if self.react.last_text.get() {
                out.push_str("<!-- -->");
            }
            self.react.last_text.set(false);
        };
        match tag {
            "title" if !in_svg && !in_noscript && !item_prop => {
                let tag_html = self.title_html(props, attrs)?;
                self.react.hoisted.borrow_mut().hoistable.push_str(&tag_html);
                self.react.last_text.set(false);
                Ok(true)
            }
            "meta" if !in_svg && !in_noscript && !item_prop => {
                separator(out);
                let html = format!("<meta{}/>", react::element_attrs(attrs, tag, None, None));
                let charset = matches!(self.get_str(props, "charSet")?, V::Str(_));
                let viewport = matches!(self.get_str(props, "name")?, V::Str(ref n) if &**n == "viewport");
                let mut h = self.react.hoisted.borrow_mut();
                if charset {
                    h.charset.push_str(&html)
                } else if viewport {
                    h.viewport.push_str(&html)
                } else {
                    h.hoistable.push_str(&html)
                }
                Ok(true)
            }
            "link" if !in_svg && !in_noscript && !item_prop => {
                let rel = self.get_str(props, "rel")?;
                let href = self.get_str(props, "href")?;
                let (V::Str(rel), V::Str(href)) = (rel, href) else {
                    return Ok(false);
                };
                if href.is_empty() {
                    return Ok(false);
                }
                if &*rel == "stylesheet" {
                    if !self.get_str(props, "precedence")?.is_nullish() {
                        return self.unsupported("a stylesheet with precedence");
                    }
                    return Ok(false);
                }
                if !self.get_str(props, "onLoad")?.is_nullish() || !self.get_str(props, "onError")?.is_nullish() {
                    return Ok(false);
                }
                separator(out);
                let html = format!("<link{}/>", react::element_attrs(attrs, tag, None, None));
                self.react.hoisted.borrow_mut().hoistable.push_str(&html);
                Ok(true)
            }
            "script" if !in_svg && !in_noscript && !item_prop => {
                let src = self.get_str(props, "src")?;
                let is_async = matches!(self.get_str(props, "async")?, V::Bool(true));
                if matches!(&src, V::Str(s) if !s.is_empty())
                    && is_async
                    && self.get_str(props, "onLoad")?.is_nullish()
                    && self.get_str(props, "onError")?.is_nullish()
                {
                    return self.unsupported("an async script resource");
                }
                Ok(false)
            }
            "style" if !in_svg && !in_noscript && !item_prop => {
                if !self.get_str(props, "precedence")?.is_nullish() && !self.get_str(props, "href")?.is_nullish() {
                    return self.unsupported("a style with precedence");
                }
                Ok(false)
            }
            "img" if self.react.in_picture.get() == 0 && !in_noscript => {
                self.image_preload(props)?;
                Ok(false)
            }
            _ => Ok(false),
        }
    }

    /// React 19 preloads an image that is not lazy: the first ten, and any of high priority, before the tree.
    fn image_preload(&self, props: &V) -> R<()> {
        let src = self.get_str(props, "src")?;
        let src_set = self.get_str(props, "srcSet")?;
        let ok_type = |v: &V| matches!(v, V::Str(_) | V::Undef | V::Null);
        let is_data = |v: &V| matches!(v, V::Str(s) if s.starts_with("data:") || s.starts_with("Data:") || s.starts_with("DATA:"));
        let loading = self.get_str(props, "loading")?;
        let priority = self.get_str(props, "fetchPriority")?;
        if matches!(&loading, V::Str(l) if &**l == "lazy")
            || !(src.truthy() || src_set.truthy())
            || !ok_type(&src)
            || !ok_type(&src_set)
            || matches!(&priority, V::Str(p) if &**p == "low")
            || is_data(&src)
            || is_data(&src_set)
        {
            return Ok(());
        }
        let sizes = match self.get_str(props, "sizes")? {
            V::Str(s) => Some(s),
            _ => None,
        };
        let key = match &src_set {
            V::Str(set) if !set.is_empty() => format!("{set}\n{}", sizes.as_deref().unwrap_or("")),
            _ => self.to_str(&src)?.to_string(),
        };
        let high = matches!(&priority, V::Str(p) if &**p == "high");
        let mut h = self.react.hoisted.borrow_mut();
        if let Some(&i) = h.promotable.get(&key) {
            if high || h.high.len() < 10 {
                h.promotable.remove(&key);
                h.high.push(i);
            }
            return Ok(());
        }
        if !h.seen_images.insert(key.clone()) {
            return Ok(());
        }
        let cross_origin = match self.get_str(props, "crossOrigin")? {
            V::Str(c) => V::str(if &*c == "use-credentials" {
                "use-credentials"
            } else {
                ""
            }),
            _ => V::Undef,
        };
        let link: Vec<(&str, V)> = vec![
            ("rel", V::str("preload")),
            ("as", V::str("image")),
            ("href", if src_set.truthy() { V::Undef } else { src.clone() }),
            ("imageSrcSet", src_set.clone()),
            ("imageSizes", sizes.map(V::Str).unwrap_or(V::Undef)),
            ("crossOrigin", cross_origin),
            ("integrity", self.get_str(props, "integrity")?),
            ("type", self.get_str(props, "type")?),
            ("fetchPriority", priority.clone()),
            ("referrerPolicy", self.get_str(props, "referrerPolicy")?),
        ];
        drop(h);
        let mut map: Vec<(String, Mj)> = Vec::new();
        for (k, v) in link {
            map.push((k.to_string(), self.to_mj(&v)?));
        }
        let html = format!(
            "<link{}/>",
            react::element_attrs(&Mj::from_iter(map), "link", None, None)
        );
        let mut h = self.react.hoisted.borrow_mut();
        let i = h.images.len();
        h.images.push(html);
        if high || h.high.len() < 10 {
            h.high.push(i);
        } else {
            h.bulk.push(i);
            h.promotable.insert(key, i);
        }
        Ok(())
    }

    /// `<title>`: its attributes and the text of a single child, as React writes it.
    fn title_html(&self, props: &V, attrs: &Mj) -> R<String> {
        let children = self.get_str(props, "children")?;
        let child = match &children {
            V::Obj(o) if o.is_array() => {
                let items = self.iterate(&children)?;
                if items.len() < 2 {
                    items.into_iter().next().unwrap_or(V::Undef)
                } else {
                    V::Undef
                }
            }
            other => other.clone(),
        };
        let mut html = format!("<title{}>", react::element_attrs(attrs, "title", None, None));
        if !child.is_nullish() && child.type_of() != "function" && child.type_of() != "symbol" {
            html.push_str(&escape(&self.to_str(&child)?));
        }
        html.push_str("</title>");
        Ok(html)
    }

    fn push_text(&self, text: &str, out: &mut String) {
        if text.is_empty() {
            return;
        }
        if self.react.last_text.get() {
            out.push_str("<!-- -->");
        }
        out.push_str(&escape(text));
        self.react.last_text.set(true);
    }

    fn render_node(&self, node: &V, out: &mut String) -> R<()> {
        let _depth = self.enter()?;
        match node {
            V::Undef | V::Null | V::Bool(_) => Ok(()),
            V::Str(s) => {
                self.push_text(s, out);
                Ok(())
            }
            V::Num(n) => {
                self.push_text(&js_number(*n), out);
                Ok(())
            }
            V::Obj(o) => {
                if o.is_array() {
                    let items = self.iterate(node)?;
                    return self.render_children(&items, out);
                }
                // A BigInt is text, as a number is; a string with a lone surrogate is written with U+FFFD for it.
                if matches!(o.0.borrow().kind, Kind::BigInt(_) | Kind::Wtf(_)) {
                    self.push_text(&self.to_str(node)?, out);
                    return Ok(());
                }
                if let Some((ty, props)) = self.element_parts(node) {
                    return self.render_element(&ty, &props, out);
                }
                if node.type_of() == "function" {
                    return Ok(());
                }
                if let Ok(V::Obj(t)) = self.get_str(node, "$$typeof") {
                    if let Kind::Symbol(name) = &t.0.borrow().kind {
                        if &**name == "react.portal" {
                            return self.unsupported("Portals are not currently supported by the server renderer");
                        }
                    }
                }
                if let Some(items) = self.child_items(node)? {
                    return self.render_children(&items, out);
                }
                Err(Ctl::Throw(
                    self.error("Error", "Objects are not valid as a React child"),
                ))
            }
        }
    }

    /// An array of children: each one at its own place in the tree, as React numbers it for `useId`.
    fn render_children(&self, items: &[V], out: &mut String) -> R<()> {
        let parent = self.react.tree.borrow().clone();
        let total = items.len() as u32;
        let mut r = Ok(());
        for (i, item) in items.iter().enumerate() {
            *self.react.tree.borrow_mut() = parent.push(total, i as u32);
            r = self.render_node(item, out);
            if r.is_err() {
                break;
            }
        }
        *self.react.tree.borrow_mut() = parent;
        r
    }

    /// A function component: called with its hooks counted from zero, and when it used `useId`, what it renders
    /// sits one level down, as React's `finishFunctionComponent` places it.
    fn render_function(&self, f: &V, args: Vec<V>, out: &mut String) -> R<()> {
        let child = self.call_component(f, args)?;
        if self.react.local_ids.get() == 0 {
            return self.render_node(&child, out);
        }
        let parent = self.react.tree.borrow().clone();
        *self.react.tree.borrow_mut() = parent.push(1, 0);
        let r = self.render_node(&child, out);
        *self.react.tree.borrow_mut() = parent;
        r
    }

    fn symbol_name(v: &V) -> Option<Str> {
        match v {
            V::Obj(o) => match &o.0.borrow().kind {
                Kind::Symbol(n) => Some(n.clone()),
                _ => None,
            },
            _ => None,
        }
    }

    fn render_element(&self, ty: &V, props: &V, out: &mut String) -> R<()> {
        match ty {
            V::Str(tag) => self.render_host(tag, props, out),
            V::Obj(o) => {
                if let Some(sym) = Self::symbol_name(ty) {
                    return match &*sym {
                        "react.fragment" | "react.strict_mode" | "react.profiler" => {
                            let children = self.get_str(props, "children")?;
                            self.render_node(&children, out)
                        }
                        "react.suspense" => self.render_suspense(props, out),
                        other => self.unsupported(format!("element type {other}")),
                    };
                }
                let kind = match &o.0.borrow().kind {
                    Kind::Context => 1,
                    Kind::Class(_) => 2,
                    Kind::Func(_) | Kind::Native(..) | Kind::Bound(..) => 3,
                    _ => 4,
                };
                match kind {
                    1 => {
                        let value = self.get_str(props, "value")?;
                        self.react.providers.borrow_mut().push((o.clone(), value));
                        let children = self.get_str(props, "children")?;
                        let r = self.render_node(&children, out);
                        self.react.providers.borrow_mut().pop();
                        r
                    }
                    2 => self.render_class(ty, props, out),
                    3 => {
                        // React's own test for a class component: a function whose prototype says it is one
                        // (`isReactComponent`, inherited from `React.Component`), as ES5-compiled classes are.
                        let is_class = matches!(o.0.borrow().kind, Kind::Func(_) | Kind::Bound(..)) && {
                            let prototype = self.get_str(ty, "prototype")?;
                            matches!(prototype, V::Obj(_)) && self.get_str(&prototype, "isReactComponent")?.truthy()
                        };
                        if is_class {
                            self.render_class(ty, props, out)
                        } else {
                            self.render_function(ty, vec![props.clone(), V::Undef], out)
                        }
                    }
                    _ => {
                        let tag = self.get_str(ty, "$$typeof")?;
                        match Self::symbol_name(&tag).as_deref() {
                            Some("react.memo") => {
                                let inner = self.get_str(ty, "type")?;
                                self.render_element(&inner, props, out)
                            }
                            Some("react.forward_ref") => {
                                let render = self.get_str(ty, "render")?;
                                let r = self.get_str(props, "ref")?;
                                self.render_function(
                                    &render,
                                    vec![props.clone(), if r.is_nullish() { V::Null } else { r }],
                                    out,
                                )
                            }
                            Some("react.lazy") => {
                                let inner = self.resolve_lazy(ty)?;
                                self.render_element(&inner, props, out)
                            }
                            Some("react.consumer") => {
                                let ctx = self.get_str(ty, "_context")?;
                                let value = ctx.obj().map(|c| self.context_value(c)).unwrap_or(V::Undef);
                                let f = self.get_str(props, "children")?;
                                let child = self.call(&f, V::Undef, vec![value])?;
                                self.render_node(&child, out)
                            }
                            _ => self.unsupported("an element type React does not know"),
                        }
                    }
                }
            }
            _ => Err(Ctl::Throw(self.error(
                "Error",
                &format!(
                    "Element type is invalid: expected a string or a class/function but got: {}",
                    ty.type_of()
                ),
            ))),
        }
    }

    /// `<Suspense>`: its children between `<!--$-->` markers, or, when something inside suspends, the fallback
    /// marked for the browser to render the children itself.
    fn render_suspense(&self, props: &V, out: &mut String) -> R<()> {
        let children = self.get_str(props, "children")?;
        let mut inner = String::new();
        self.react.last_text.set(false);
        match self.render_node(&children, &mut inner) {
            Ok(()) => {
                out.push_str("<!--$-->");
                out.push_str(&inner);
                out.push_str("<!--/$-->");
            }
            Err(Ctl::Throw(e)) if self.is_suspension(&e) => {
                out.push_str("<!--$!--><template></template>");
                self.react.last_text.set(false);
                let fallback = self.get_str(props, "fallback")?;
                self.render_node(&fallback, out)?;
                out.push_str("<!--/$-->");
            }
            Err(e) => return Err(e),
        }
        self.react.last_text.set(false);
        Ok(())
    }

    /// The component a `React.lazy` stands for, once its module has loaded; until then the render suspends.
    fn resolve_lazy(&self, lazy: &V) -> R<V> {
        let payload = self.get_str(lazy, "_payload")?;
        let status = self.get_str(&payload, "_status")?;
        let result = self.get_str(&payload, "_result")?;
        let thenable = match status {
            V::Num(1.0) => return self.get_str(&result, "default"),
            V::Num(2.0) => return Err(Ctl::Throw(result)),
            V::Num(0.0) => result,
            _ => {
                let t = self.call(&result, V::Undef, vec![])?;
                self.set(&payload, "_status", V::Num(0.0))?;
                self.set(&payload, "_result", t.clone())?;
                t
            }
        };
        let settled = match &thenable {
            V::Obj(o) => match &o.0.borrow().kind {
                Kind::Promise(p) => p.settled(),
                _ => None,
            },
            _ => None,
        };
        match settled {
            Some(Ok(module)) => {
                self.set(&payload, "_status", V::Num(1.0))?;
                self.set(&payload, "_result", module.clone())?;
                self.get_str(&module, "default")
            }
            Some(Err(e)) => {
                self.set(&payload, "_status", V::Num(2.0))?;
                self.set(&payload, "_result", e.clone())?;
                Err(Ctl::Throw(e))
            }
            None => {
                if let V::Obj(p) = &thenable {
                    self.react.suspended.borrow_mut().push(p.clone());
                }
                self.suspend()
            }
        }
    }

    pub fn suspend<T>(&self) -> R<T> {
        Err(Ctl::Throw(self.error("LyiteSuspended", "a component suspended")))
    }

    pub fn is_suspension(&self, v: &V) -> bool {
        matches!(v, V::Obj(o) if matches!(o.own("name"), Some(Slot::Data(V::Str(s))) if &*s == "LyiteSuspended"))
    }

    fn render_class(&self, ctor: &V, props: &V, out: &mut String) -> R<()> {
        let context_type = self.get_str(ctor, "contextType")?;
        let context = match &context_type {
            V::Obj(c) if matches!(c.0.borrow().kind, Kind::Context) => self.context_value(c),
            _ => V::Obj(O::new(Kind::Plain, None)),
        };
        let inst = self.construct(ctor, vec![props.clone(), context.clone()])?;
        let state = self.get_str(&inst, "state")?;
        self.set(&inst, "props", props.clone())?;
        self.set(
            &inst,
            "state",
            if matches!(state, V::Undef) {
                V::Null
            } else {
                state.clone()
            },
        )?;
        self.set(&inst, "context", context)?;
        let derive = self.get_str(ctor, "getDerivedStateFromProps")?;
        if derive.type_of() == "function" {
            let cur = self.get_str(&inst, "state")?;
            let partial = self.call(&derive, V::Undef, vec![props.clone(), cur.clone()])?;
            if !partial.is_nullish() {
                let next = O::new(Kind::Plain, None);
                self.copy_props(&cur, &next)?;
                self.copy_props(&partial, &next)?;
                self.set(&inst, "state", V::Obj(next))?;
            }
        } else if self.get_str(&inst, "getSnapshotBeforeUpdate")?.type_of() != "function" {
            for m in ["UNSAFE_componentWillMount", "componentWillMount"] {
                let f = self.get_str(&inst, m)?;
                if f.type_of() == "function" {
                    self.call(&f, inst.clone(), vec![])?;
                }
            }
        }
        let render = self.get_str(&inst, "render")?;
        let child = self.call(&render, inst.clone(), vec![])?;
        self.render_node(&child, out)
    }

    /// A value as React's attribute code sees it: functions and symbols are left out.
    fn to_mj(&self, v: &V) -> R<Mj> {
        Ok(match v {
            V::Undef => Mj::UNDEFINED,
            V::Null => Mj::from(()),
            V::Bool(b) => Mj::from(*b),
            V::Num(n) => {
                if n.fract() == 0.0 && n.abs() < 9e15 {
                    Mj::from(*n as i64)
                } else {
                    Mj::from(*n)
                }
            }
            V::Str(s) => Mj::from(&**s),
            V::Obj(o) => {
                if v.type_of() == "function" || v.type_of() == "symbol" {
                    return Ok(Mj::UNDEFINED);
                }
                // A BigInt is written as its digits, as `'' + value` writes it.
                if matches!(o.0.borrow().kind, Kind::BigInt(_) | Kind::Wtf(_)) {
                    return Ok(Mj::from(&*self.to_str(v)?));
                }
                if o.is_array() {
                    let mut items = Vec::new();
                    for i in self.iterate(v)? {
                        items.push(self.to_mj(&i)?);
                    }
                    return Ok(Mj::from(items));
                }
                if matches!(o.0.borrow().kind, Kind::Date(_)) {
                    return Ok(Mj::from(&*self.to_str(v)?));
                }
                let mut map: Vec<(String, Mj)> = Vec::new();
                for k in o.keys() {
                    if k.starts_with("@@") {
                        continue;
                    }
                    let value = self.get_str(v, &k)?;
                    map.push((k.to_string(), self.to_mj(&value)?));
                }
                Mj::from_iter(map)
            }
        })
    }

    /// Props as React's attribute writer sees them, in order: objects other than `style` become their string form.
    /// A custom element (`custom` is true) writes no attribute for an object.
    fn attr_props(&self, props: &V, custom: bool) -> R<Mj> {
        let mut map: Vec<(String, Mj)> = Vec::new();
        if let V::Obj(o) = props {
            for k in o.keys() {
                if matches!(&*k, "children" | "dangerouslySetInnerHTML") {
                    continue;
                }
                let value = self.get_str(props, &k)?;
                let mj = if &*k == "style" {
                    self.to_mj(&value)?
                } else {
                    match &value {
                        V::Obj(_) if value.type_of() == "object" && custom => Mj::UNDEFINED,
                        V::Obj(_) if value.type_of() == "object" => Mj::from(&*self.to_str(&value)?),
                        _ => self.to_mj(&value)?,
                    }
                };
                map.push((k.to_string(), mj));
            }
        }
        Ok(Mj::from_iter(map))
    }

    fn render_host(&self, tag: &str, props: &V, out: &mut String) -> R<()> {
        // React's own check: a tag name from data can never break out of the tag.
        let mut chars = tag.chars();
        let valid = chars.next().is_some_and(|c| c.is_ascii_alphabetic())
            && chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, ':' | '_' | '.' | '-'));
        if !valid {
            return Err(Ctl::Throw(self.error("Error", &format!("Invalid tag: {tag}"))));
        }
        let attrs = self.attr_props(props, react::is_custom_element(tag))?;
        if self.hoist(tag, props, &attrs, out)? {
            return Ok(());
        }
        if tag == "title" {
            // In an `<svg>`, a `<noscript>` or with `itemProp`: written in place, the same way.
            let html = self.title_html(props, &attrs)?;
            out.push_str(&html);
            self.react.last_text.set(false);
            return Ok(());
        }
        let children = self.get_str(props, "children")?;
        self.react.last_text.set(false);
        out.push('<');
        out.push_str(tag);
        match tag {
            "option" => {
                let selected = self.react.select.borrow().last().cloned();
                let label = if selected.is_some() {
                    Some(self.text_content(&children)?)
                } else {
                    None
                };
                out.push_str(&react::element_attrs(&attrs, tag, selected.as_ref(), label.as_deref()));
            }
            _ => out.push_str(&react::element_attrs(&attrs, tag, None, None)),
        }
        if VOID.contains(&tag) {
            out.push_str("/>");
            self.react.last_text.set(false);
            return Ok(());
        }
        out.push('>');
        if tag == "textarea" {
            out.push_str(&react::textarea_content(&attrs));
            out.push_str("</textarea>");
            self.react.last_text.set(false);
            return Ok(());
        }
        let inner = self.get_str(props, "dangerouslySetInnerHTML")?;
        if !inner.is_nullish() {
            let html = self.get_str(&inner, "__html")?;
            if !html.is_nullish() {
                out.push_str(&self.to_str(&html)?);
            }
        }
        let is_select = tag == "select";
        if is_select {
            // An array stays one: a `<select multiple>` marks every option it lists.
            let mut value = self.get_str(props, "value")?;
            if value.is_nullish() {
                value = self.get_str(props, "defaultValue")?;
            }
            let selected = match &value {
                V::Obj(o) if !o.is_array() && value.type_of() == "object" => Mj::from(&*self.to_str(&value)?),
                _ => self.to_mj(&value)?,
            };
            self.react.select.borrow_mut().push(selected);
        }
        let scope = match tag {
            "svg" => Some(&self.react.in_svg),
            "picture" => Some(&self.react.in_picture),
            "noscript" => Some(&self.react.in_noscript),
            _ => None,
        };
        if let Some(c) = scope {
            c.set(c.get() + 1);
        }
        let opens_foreign = tag.eq_ignore_ascii_case("svg") || tag.eq_ignore_ascii_case("math");
        if opens_foreign {
            self.react.in_foreign.set(self.react.in_foreign.get() + 1);
        }
        // Inside `<svg>` or `<math>` a browser parses a script's or a style's text as markup, so there it is
        // escaped as any text is. React writes it raw there too, which lets text that holds a tag (`</style><img
        // onerror=…>`) place that element in the page; the browser reads the escaped text as the same characters.
        let foreign = self.react.in_foreign.get() > 0;
        let raw = |text: &str, rest: &str, lower: &str, upper: &str| {
            if foreign {
                escape(text)
            } else {
                react::raw_text(text, rest, lower, upper)
            }
        };
        let result = match &children {
            // Raw text, as React writes it: a script's string, and a style's one child, with only a closing tag
            // that would end it early escaped.
            V::Str(s) if tag == "script" => {
                out.push_str(&raw(s, "cript", "\\u0073", "\\u0053"));
                Ok(())
            }
            _ if tag == "script" => Ok(()),
            _ if tag == "style" => {
                let child = match &children {
                    V::Obj(o) if o.is_array() => {
                        let items = self.iterate(&children)?;
                        if items.len() < 2 {
                            items.into_iter().next().unwrap_or(V::Undef)
                        } else {
                            V::Undef
                        }
                    }
                    other => other.clone(),
                };
                if !child.is_nullish() && !matches!(child.type_of(), "function" | "symbol") {
                    out.push_str(&raw(&self.to_str(&child)?, "tyle", "\\73 ", "\\53 "));
                }
                Ok(())
            }
            V::Str(s) => {
                if matches!(tag, "pre" | "listing") && s.starts_with('\n') {
                    out.push('\n');
                }
                out.push_str(&escape(s));
                Ok(())
            }
            _ => self.render_node(&children, out),
        };
        if is_select {
            self.react.select.borrow_mut().pop();
        }
        if let Some(c) = scope {
            c.set(c.get() - 1);
        }
        if opens_foreign {
            self.react.in_foreign.set(self.react.in_foreign.get() - 1);
        }
        result?;
        out.push_str("</");
        out.push_str(tag);
        out.push('>');
        self.react.last_text.set(false);
        Ok(())
    }

    /// The text of an option's children, for comparing with the select's value.
    fn text_content(&self, v: &V) -> R<String> {
        Ok(match v {
            V::Str(s) => s.to_string(),
            V::Num(n) => js_number(*n),
            V::Obj(o) if matches!(o.0.borrow().kind, Kind::BigInt(_) | Kind::Wtf(_)) => self.to_str(v)?.to_string(),
            V::Obj(o) if o.is_array() => {
                let mut s = String::new();
                for i in self.iterate(v)? {
                    s.push_str(&self.text_content(&i)?);
                }
                s
            }
            _ => String::new(),
        })
    }
}
