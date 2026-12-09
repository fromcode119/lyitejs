//! Globals a server-side JavaScript host gives a program besides the language's own: `structuredClone`, and the
//! `Request` (with its `Headers` and an abort signal that never fires) a router's server-side handler is given.

use std::collections::HashMap;

use super::interp::{Ctl, Interp, R};
use super::table::Table;
use super::value::{Kind, Slot, O, V};

/// What a clone has copied so far, by the address of each original.
type Memory = HashMap<*const (), V, foldhash::fast::RandomState>;

fn address(o: &O) -> *const () {
    std::rc::Rc::as_ptr(&o.0) as *const ()
}

impl Interp<'_> {
    pub fn host_native(&self, name: &'static str, this: &V, args: &[V]) -> R<V> {
        let a = |i: usize| args.get(i).cloned().unwrap_or(V::Undef);
        Ok(match name {
            "structuredClone" => {
                let mut memory = Memory::default();
                return self.structured_clone(&a(0), &mut memory);
            }
            "Request" | "Headers" | "Response" => {
                return self.type_error(format!("Class constructor {name} cannot be invoked without 'new'"))
            }
            "headers.get" | "headers.has" => {
                let key = self.to_str(&a(0))?.to_ascii_lowercase();
                let found = self.header_list(this)?.into_iter().find(|(k, _)| *k == key);
                match (name, found) {
                    ("headers.has", found) => V::Bool(found.is_some()),
                    (_, Some((_, value))) => V::str(&value),
                    (_, None) => V::Null,
                }
            }
            "headers.set" | "headers.append" | "headers.delete" => {
                let key = self.to_str(&a(0))?.to_ascii_lowercase();
                let mut list = self.header_list(this)?;
                let value = if name == "headers.delete" {
                    None
                } else {
                    Some(self.to_str(&a(1))?.trim().to_string())
                };
                match (name, list.iter_mut().find(|(k, _)| *k == key), value) {
                    ("headers.append", Some((_, old)), Some(v)) => *old = format!("{old}, {v}"),
                    ("headers.delete", _, _) => list.retain(|(k, _)| *k != key),
                    (_, Some((_, old)), Some(v)) => *old = v,
                    (_, None, Some(v)) => list.push((key, v)),
                    _ => {}
                }
                self.set_header_list(this, list);
                V::Undef
            }
            "headers.forEach" => {
                for (k, v) in self.sorted_headers(this)? {
                    self.call(&a(0), a(1), vec![V::str(&v), V::str(&k), this.clone()])?;
                }
                V::Undef
            }
            "headers.entries" | "headers.keys" | "headers.values" => {
                let items = self
                    .sorted_headers(this)?
                    .into_iter()
                    .map(|(k, v)| match name {
                        "headers.keys" => V::str(&k),
                        "headers.values" => V::str(&v),
                        _ => self.array(vec![V::str(&k), V::str(&v)]),
                    })
                    .collect();
                self.array(items)
            }
            "signal.addEventListener" | "signal.removeEventListener" | "signal.throwIfAborted" => V::Undef,
            _ => return self.unsupported(format!("{name}()")),
        })
    }

    /// `new Request(input, init)`: the URL resolved, the method, the headers and the signal; a request made here
    /// has no body and is never aborted.
    pub fn construct_request(&self, args: &[V]) -> R<V> {
        let a = |i: usize| args.get(i).cloned().unwrap_or(V::Undef);
        let (input, init) = (a(0), a(1));
        let from = matches!(&input, V::Obj(o) if o.own("@@request").is_some());
        let field = |key: &str| -> R<V> {
            let given = if init.is_nullish() {
                V::Undef
            } else {
                self.get_str(&init, key)?
            };
            Ok(match given {
                V::Undef if from => self.get_str(&input, key)?,
                other => other,
            })
        };
        let url = if from {
            self.get_str(&input, "url")?
        } else {
            let url = self.construct_url("URL", &[V::Str(self.to_str(&input)?)])?;
            self.get_str(&url, "href")?
        };
        let method = match field("method")? {
            V::Undef => "GET".to_string(),
            m => {
                let m = self.to_str(&m)?.to_string();
                let upper = m.to_ascii_uppercase();
                if matches!(upper.as_str(), "DELETE" | "GET" | "HEAD" | "OPTIONS" | "POST" | "PUT") {
                    upper
                } else {
                    m
                }
            }
        };
        let headers = self.construct_headers(&field("headers")?)?;
        let signal = match field("signal")? {
            s if !s.is_nullish() => s,
            _ => {
                let proto = self.cached_proto("AbortSignal.prototype", |p| {
                    for m in ["addEventListener", "removeEventListener", "throwIfAborted"] {
                        p.set_own(m, self.native(signal_method(m)));
                    }
                });
                let s = O::new(Kind::Plain, Some(proto));
                s.set_own("aborted", V::Bool(false));
                s.set_own("reason", V::Undef);
                s.set_own("onabort", V::Null);
                V::Obj(s)
            }
        };
        let r = O::new(Kind::Plain, Some(self.host_prototype("Request")));
        r.set_own("@@request", V::Bool(true));
        r.hide("@@request");
        for (k, v) in [
            ("method", V::str(&method)),
            ("url", url),
            ("headers", headers),
            ("signal", signal),
            ("body", V::Null),
            ("bodyUsed", V::Bool(false)),
            ("redirect", V::str("follow")),
            ("mode", V::str("cors")),
            ("credentials", V::str("same-origin")),
            ("cache", V::str("default")),
        ] {
            r.set_own(k, v);
        }
        Ok(V::Obj(r))
    }

    /// `new Headers(init)`, from another `Headers`, an array of pairs, or an object's own properties.
    pub fn construct_headers(&self, init: &V) -> R<V> {
        let mut list: Vec<(String, String)> = Vec::new();
        let mut add = |k: &str, v: &str| {
            let k = k.to_ascii_lowercase();
            match list.iter_mut().find(|(x, _)| *x == k) {
                Some((_, old)) => *old = format!("{old}, {}", v.trim()),
                None => list.push((k, v.trim().to_string())),
            }
        };
        match init {
            V::Obj(o) if o.own("@@headers").is_some() => {
                for (k, v) in self.header_list(init)? {
                    add(&k, &v);
                }
            }
            V::Obj(o) if o.is_array() => {
                for pair in self.iterate(init)? {
                    let (k, v) = (self.get_str(&pair, "0")?, self.get_str(&pair, "1")?);
                    add(&self.to_str(&k)?, &self.to_str(&v)?);
                }
            }
            V::Obj(o) => {
                for k in o.keys() {
                    let v = self.get_str(init, &k)?;
                    add(&k, &self.to_str(&v)?);
                }
            }
            _ => {}
        }
        let h = O::new(Kind::Plain, Some(self.host_prototype("Headers")));
        self.set_header_list(&V::Obj(h.clone()), list);
        Ok(V::Obj(h))
    }

    /// `Request.prototype` and `Headers.prototype`, for `instanceof`, and the methods a `Headers` has.
    pub fn host_prototype(&self, n: &str) -> O {
        if n == "Headers" {
            return self.cached_proto("Headers.prototype", |p| {
                for m in [
                    "get", "has", "set", "append", "delete", "forEach", "entries", "keys", "values",
                ] {
                    p.set_own(m, self.native(headers_method(m)));
                    p.hide(m);
                }
                p.set_own("@@Symbol.iterator", self.native("headers.entries"));
                p.hide("@@Symbol.iterator");
            });
        }
        if n == "Response" {
            return self.response_prototype();
        }
        self.cached_proto("Request.prototype", |_| {})
    }

    pub(super) fn header_list(&self, h: &V) -> R<Vec<(String, String)>> {
        let list = match h.obj().and_then(|o| o.own("@@headers")) {
            Some(Slot::Data(l)) => l,
            _ => return self.type_error("Illegal invocation"),
        };
        let mut out = Vec::new();
        for pair in self.iterate(&list)? {
            let (k, v) = (self.get_str(&pair, "0")?, self.get_str(&pair, "1")?);
            out.push((self.to_str(&k)?.to_string(), self.to_str(&v)?.to_string()));
        }
        Ok(out)
    }

    pub(super) fn set_header_list(&self, h: &V, list: Vec<(String, String)>) {
        if let Some(o) = h.obj() {
            let pairs = list
                .into_iter()
                .map(|(k, v)| self.array(vec![V::str(&k), V::str(&v)]))
                .collect();
            o.set_own("@@headers", self.array(pairs));
            o.hide("@@headers");
        }
    }

    /// The headers in the order `Headers` iterates them: by name.
    fn sorted_headers(&self, h: &V) -> R<Vec<(String, String)>> {
        let mut list = self.header_list(h)?;
        list.sort();
        Ok(list)
    }

    /// The HTML standard's structured clone, for the values a program holds as data: primitives, plain objects
    /// (an instance of a class becomes a plain object of its own enumerable properties), arrays, `Map`, `Set`,
    /// `Date`, `RegExp` and errors. An object reached twice is cloned once, so shared parts and cycles are kept.
    /// A function, a symbol, a promise or a proxy cannot be cloned: `DataCloneError`, as a browser or Node throws.
    fn structured_clone(&self, v: &V, memory: &mut Memory) -> R<V> {
        let V::Obj(o) = v else { return Ok(v.clone()) };
        if let Some(copy) = memory.get(&address(o)) {
            return Ok(copy.clone());
        }
        let _depth = self.enter()?;
        enum Shape {
            Object,
            Array(Vec<V>),
            Map(Vec<(V, V)>),
            Set(Vec<V>),
            Done(V),
            Error,
            Refused,
        }
        let shape = match &o.0.borrow().kind {
            Kind::Plain | Kind::Element | Kind::Context => Shape::Object,
            Kind::Array(_) if o.0.borrow().item_accessors() => Shape::Array(self.read_items(o)?),
            Kind::Array(items) => Shape::Array(items.clone()),
            Kind::Map(pairs) => Shape::Map(pairs.to_vec()),
            Kind::Set(items) => Shape::Set(items.to_vec()),
            Kind::Date(t) => Shape::Done(V::Obj(O::new(Kind::Date(*t), None))),
            Kind::Regex(re, src, flags, _) => Shape::Done(V::Obj(O::new(
                Kind::Regex(re.clone(), src.clone(), flags.clone(), super::value::LastIndex::At(0)),
                None,
            ))),
            Kind::Error => Shape::Error,
            // Functions, classes, symbols, promises, proxies.
            _ => Shape::Refused,
        };
        let copy = match shape {
            Shape::Done(copy) => copy,
            Shape::Refused => {
                let what = match v.type_of() {
                    "function" | "symbol" => self.describe(v),
                    _ => "#<Object>".to_string(),
                };
                return Err(Ctl::Throw(
                    self.error("DataCloneError", &format!("{what} could not be cloned.")),
                ));
            }
            Shape::Array(items) => {
                let copy = O::new(Kind::Array(Vec::new()), None);
                memory.insert(address(o), V::Obj(copy.clone()));
                let mut out = Vec::with_capacity(items.len());
                for item in &items {
                    out.push(self.structured_clone(item, memory)?);
                }
                copy.0.borrow_mut().kind = Kind::Array(out);
                return Ok(V::Obj(copy));
            }
            Shape::Map(pairs) => {
                let copy = O::new(Kind::Map(Default::default()), None);
                memory.insert(address(o), V::Obj(copy.clone()));
                let mut out = Vec::with_capacity(pairs.len());
                for (k, value) in &pairs {
                    out.push((self.structured_clone(k, memory)?, self.structured_clone(value, memory)?));
                }
                copy.0.borrow_mut().kind = Kind::Map(Box::new(Table::from_entries(out)));
                return Ok(V::Obj(copy));
            }
            Shape::Set(items) => {
                let copy = O::new(Kind::Set(Default::default()), None);
                memory.insert(address(o), V::Obj(copy.clone()));
                let mut out = Vec::with_capacity(items.len());
                for item in &items {
                    out.push(self.structured_clone(item, memory)?);
                }
                copy.0.borrow_mut().kind = Kind::Set(Box::new(Table::from_entries(out)));
                return Ok(V::Obj(copy));
            }
            Shape::Error => {
                // The standard keeps the name when it is one of the built-in error types, and the message.
                let name = match self.get_str(v, "name")? {
                    V::Str(n)
                        if matches!(
                            &*n,
                            "EvalError" | "RangeError" | "ReferenceError" | "SyntaxError" | "TypeError" | "URIError"
                        ) =>
                    {
                        n
                    }
                    _ => "Error".into(),
                };
                let message = match o.own("message") {
                    Some(Slot::Data(m)) => self.to_str(&m)?,
                    _ => "".into(),
                };
                let copy = self.error(&name, &message);
                if let Some(Slot::Data(V::Str(stack))) = o.own("stack") {
                    self.set(&copy, "stack", V::Str(stack))?;
                }
                copy
            }
            Shape::Object => {
                let copy = O::new(Kind::Plain, None);
                memory.insert(address(o), V::Obj(copy.clone()));
                for k in o.keys() {
                    // A symbol-keyed property is not cloned.
                    if k.starts_with("@@") {
                        continue;
                    }
                    let value = self.get_str(v, &k)?;
                    let value = self.structured_clone(&value, memory)?;
                    copy.set_own(&k, value);
                }
                return Ok(V::Obj(copy));
            }
        };
        memory.insert(address(o), copy.clone());
        Ok(copy)
    }
}

fn headers_method(m: &str) -> &'static str {
    match m {
        "get" => "headers.get",
        "has" => "headers.has",
        "set" => "headers.set",
        "append" => "headers.append",
        "delete" => "headers.delete",
        "forEach" => "headers.forEach",
        "entries" => "headers.entries",
        "keys" => "headers.keys",
        _ => "headers.values",
    }
}

fn signal_method(m: &str) -> &'static str {
    match m {
        "addEventListener" => "signal.addEventListener",
        "removeEventListener" => "signal.removeEventListener",
        _ => "signal.throwIfAborted",
    }
}
