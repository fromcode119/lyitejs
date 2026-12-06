//! React on the server, for translated components: elements, components with hooks, class components,
//! context, and the HTML React's `renderToString` writes for them.

use minijinja::Value as Mj;
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

use super::interp::{Ctl, Cx, Interp, R};
use super::ir::E;
use super::value::{Kind, Slot, O, V};
use crate::{escape, js_number, react};

const REACT_NAMES: &[&str] = &[
    "React", "React.Component", "React.PureComponent", "React.createElement", "React.cloneElement", "React.createContext",
    "React.createRef", "React.forwardRef", "React.memo", "React.isValidElement", "React.startTransition", "React.createPortal",
    "React.Children", "React.Children.map", "React.Children.forEach", "React.Children.toArray", "React.Children.count",
    "React.Children.only", "React.useState", "React.useReducer", "React.useMemo", "React.useCallback", "React.useRef",
    "React.useContext", "React.useEffect", "React.useLayoutEffect", "React.useInsertionEffect", "React.useId",
    "React.useSyncExternalStore", "React.useTransition", "React.useDeferredValue", "React.useOptimistic",
    "React.useActionState", "React.useImperativeHandle", "React.useDebugValue", "React.use", "React.lazy",
    "React.setState", "React.forceUpdate", "React.noop", "React.flushSync",
];

const VOID: &[&str] = &["area", "base", "br", "col", "embed", "hr", "img", "input", "keygen", "link", "meta", "param", "source", "track", "wbr"];

#[derive(Default)]
pub struct ReactState {
    symbols: RefCell<HashMap<String, V>>,
    protos: RefCell<HashMap<&'static str, O>>,
    /// Providers above the component being rendered: the context and its value.
    providers: RefCell<Vec<(O, V)>>,
    /// The value of the `<select>` being rendered, for its options.
    select: RefCell<Vec<Mj>>,
    last_text: Cell<bool>,
    id_counter: Cell<u32>,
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
        let v = V::Obj(O::new(Kind::Symbol(Rc::from(name)), None));
        self.react.symbols.borrow_mut().insert(name.to_string(), v.clone());
        v
    }

    pub fn react_value(&self, n: &str) -> V {
        match n {
            "*" | "default" => self.native("React"),
            "Fragment" => self.registered_symbol("react.fragment"),
            "StrictMode" => self.registered_symbol("react.strict_mode"),
            "Suspense" => self.registered_symbol("react.suspense"),
            "Profiler" => self.registered_symbol("react.profiler"),
            other => match react_name(&format!("React.{other}")) {
                Some(full) => self.native(full),
                None => V::Undef,
            },
        }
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
        el.set_own("ref", props.own("ref").and_then(|s| if let Slot::Data(v) = s { Some(v) } else { None }).unwrap_or(V::Null));
        el.set_own("props", V::Obj(props));
        el.0.borrow_mut().frozen = true;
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
        if !matches!(ty.obj().map(|o| matches!(o.0.borrow().kind, Kind::Class(_))), Some(true)) {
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
                    if &*k == "key" {
                        key = if matches!(value, V::Undef) { V::Null } else { V::Str(self.to_str(&value)?) };
                    } else {
                        p.set_own(&k, value);
                    }
                }
                E::Spread { v } => {
                    let src = self.eval(v, cx)?;
                    if let V::Obj(s) = &src {
                        for k in s.keys() {
                            let value = self.get_str(&src, &k)?;
                            if &*k == "key" {
                                key = if matches!(value, V::Undef) { V::Null } else { V::Str(self.to_str(&value)?) };
                            } else {
                                p.set_own(&k, value);
                            }
                        }
                    }
                }
                _ => return self.unsupported("JSX attribute"),
            }
        }
        let kids = self.args(children, cx)?;
        self.with_children(&p, kids);
        self.default_props(&ty, &p)?;
        Ok(self.make_element(ty, p, key))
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

    fn flatten_children(&self, v: &V, out: &mut Vec<V>) -> R<()> {
        match v {
            V::Obj(o) if o.is_array() => {
                for item in self.iterate(v)? {
                    self.flatten_children(&item, out)?;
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
                            "key" => key = if matches!(value, V::Undef) { V::Null } else { V::Str(self.to_str(&value)?) },
                            "__self" | "__source" => {}
                            _ => p.set_own(&k, value),
                        }
                    }
                }
                self.with_children(&p, args.iter().skip(2).cloned().collect());
                self.default_props(&ty, &p)?;
                self.make_element(ty, p, key)
            }
            "React.cloneElement" => {
                let Some((ty, old)) = self.element_parts(&a(0)) else { return self.type_error("cloneElement of a value that is not an element") };
                let p = O::new(Kind::Plain, None);
                if let V::Obj(o) = &old {
                    self.copy_props(&old, &p)?;
                    let _ = o;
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
            "React.lazy" => return self.unsupported("React.lazy on the server"),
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
                    return Err(Ctl::Throw(self.error("Error", "React.Children.only expected to receive a single React element child.")));
                }
                a(0)
            }
            "React.useState" | "React.useReducer" => {
                let init = if name == "React.useState" {
                    a(0)
                } else if args.len() > 2 {
                    self.call(&a(2), V::Undef, vec![a(1)])?
                } else {
                    a(1)
                };
                let value = if name == "React.useState" && init.type_of() == "function" { self.call(&init, V::Undef, vec![])? } else { init };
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
                _ => return self.unsupported("use() of something other than a context"),
            },
            "React.useEffect" | "React.useLayoutEffect" | "React.useInsertionEffect" | "React.useImperativeHandle" | "React.useDebugValue" | "React.noop" | "React.forceUpdate" => V::Undef,
            "React.useId" => {
                // React 19.0 writes ids as `:R<n>:` from the tree position; only the first one is known to match.
                let n = self.react.id_counter.get();
                self.react.id_counter.set(n + 1);
                return self.unsupported(format!("useId (#{n})"));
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
                let partial = if a(0).type_of() == "function" { self.call(&a(0), this.clone(), vec![state.clone(), props])? } else { a(0) };
                if !partial.is_nullish() {
                    let next = O::new(Kind::Plain, None);
                    self.copy_props(&state, &next)?;
                    self.copy_props(&partial, &next)?;
                    self.set(this, "state", V::Obj(next))?;
                }
                V::Undef
            }
            "React" | "React.Children" | "React.Component" | "React.PureComponent" => return self.type_error(format!("{name} is not a function")),
            _ => return self.unsupported(format!("{name}()")),
        })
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
        let mut out = String::new();
        self.render_node(node, &mut out)?;
        Ok(out)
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
                    for item in self.iterate(node)? {
                        self.render_node(&item, out)?;
                    }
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
                if self.has(node, "@@Symbol.iterator") {
                    for item in self.iterate(node)? {
                        self.render_node(&item, out)?;
                    }
                    return Ok(());
                }
                Err(Ctl::Throw(self.error("Error", "Objects are not valid as a React child")))
            }
        }
    }

    fn symbol_name(v: &V) -> Option<Rc<str>> {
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
                        "react.fragment" | "react.strict_mode" | "react.profiler" | "react.suspense" => {
                            let children = self.get_str(props, "children")?;
                            self.render_node(&children, out)
                        }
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
                        let child = self.call(ty, V::Undef, vec![props.clone(), V::Undef])?;
                        self.render_node(&child, out)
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
                                let child = self.call(&render, V::Undef, vec![props.clone(), if r.is_nullish() { V::Null } else { r }])?;
                                self.render_node(&child, out)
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
            _ => Err(Ctl::Throw(self.error("Error", &format!("Element type is invalid: expected a string or a class/function but got: {}", ty.type_of())))),
        }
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
        self.set(&inst, "state", if matches!(state, V::Undef) { V::Null } else { state.clone() })?;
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
    fn attr_props(&self, props: &V) -> R<Mj> {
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
        let valid = chars.next().is_some_and(|c| c.is_ascii_alphabetic()) && chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, ':' | '_' | '.' | '-'));
        if !valid {
            return Err(Ctl::Throw(self.error("Error", &format!("Invalid tag: {tag}"))));
        }
        let attrs = self.attr_props(props)?;
        let children = self.get_str(props, "children")?;
        self.react.last_text.set(false);
        out.push('<');
        out.push_str(tag);
        match tag {
            "option" => {
                let selected = self.react.select.borrow().last().cloned();
                let label = if selected.is_some() { Some(self.text_content(&children)?) } else { None };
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
            self.react.select.borrow_mut().push(react::select_value(&attrs));
        }
        let result = match &children {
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
