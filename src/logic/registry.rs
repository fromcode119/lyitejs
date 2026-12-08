//! Which of JavaScript's built-ins the runtime provides, answered by the runtime itself.
//!
//! The compiler asks with the members the standard library declares (`lyite builtins <candidates.json>`) and
//! keeps the answer in `compiler/src/builtins.json`, so a translation names every built-in the code uses that is
//! not here. The answer is found by reading each member the way a render reads it, so it cannot drift from what a
//! render does. At run time, a call of a member a built-in value does not have names that member instead of
//! saying only that something is not a function.

use std::collections::BTreeMap;

use super::interp::{written, Interp, R};
use super::ir::{Lit, E};
use super::value::{Kind, O, V};

/// What the compiler asks: for each owner (`globalThis`, `String`, `String.prototype`, `Intl.NumberFormat`, …)
/// the members the standard library gives it.
pub type Candidates = BTreeMap<String, Vec<String>>;

/// For each owner, the members asked about that the runtime provides; `None` when the runtime could not make a
/// value to read them from, so nothing is known about them.
pub type Provided = BTreeMap<String, Option<Vec<String>>>;

pub fn probe(candidates: &Candidates) -> Result<Provided, String> {
    let logic = super::Logic::from_json(r#"{"version":1,"entries":{},"globals":{}}"#)?;
    let it = Interp::new(&logic.program, V::Undef, 0.0);
    Ok(candidates
        .iter()
        .map(|(owner, members)| (owner.clone(), it.provided(owner, members)))
        .collect())
}

impl Interp<'_> {
    fn provided(&self, owner: &str, members: &[String]) -> Option<Vec<String>> {
        if owner == "globalThis" {
            return Some(
                members
                    .iter()
                    .filter(|m| m.as_str() == "undefined" || !matches!(self.global_value(m), V::Undef))
                    .cloned()
                    .collect(),
            );
        }
        let value = match owner.strip_suffix(".prototype") {
            Some(ctor) => match self.path_value(ctor) {
                V::Undef => V::Undef,
                c => self.sample(ctor, &c)?,
            },
            None => self.path_value(owner),
        };
        if matches!(value, V::Undef) {
            return Some(Vec::new());
        }
        Some(
            members
                .iter()
                .filter(|m| self.get_str(&value, m).is_ok_and(|v| !matches!(v, V::Undef)))
                .cloned()
                .collect(),
        )
    }

    /// A global read through its properties: `Intl.NumberFormat`.
    fn path_value(&self, path: &str) -> V {
        let mut parts = path.split('.');
        let mut v = self.global_value(parts.next().unwrap_or(""));
        for p in parts {
            if matches!(v, V::Undef) {
                break;
            }
            v = self.get_str(&v, p).unwrap_or(V::Undef);
        }
        v
    }

    /// A value whose prototype is `<ctor>.prototype`, made as a program makes one.
    fn sample(&self, ctor: &str, c: &V) -> Option<V> {
        let s = |t: &str| V::str(t);
        let made: R<V> = match ctor {
            "String" => Ok(s("a")),
            "Number" => Ok(V::Num(1.0)),
            "Boolean" => Ok(V::Bool(true)),
            "Object" => Ok(V::Obj(O::new(Kind::Plain, None))),
            "Array" => Ok(self.array(Vec::new())),
            "Function" => Ok(self.native("parseInt")),
            "Symbol" => self.call_native("Symbol", V::Undef, &[s("a")]),
            "BigInt" => self.call_native("BigInt", V::Undef, &[V::Num(1.0)]),
            "Promise" => self.call_native("Promise.resolve", V::Undef, &[V::Undef]),
            // An abstract class: what inherits from its prototype is an iterator.
            "Iterator" => self.sample_iterator(),
            "RegExp" => self.regex("a", ""),
            "Date" => self.construct(c, vec![V::Num(0.0)]),
            "URL" => self.construct(c, vec![s("https://example.com/")]),
            "Intl.DisplayNames" => {
                let options = O::new(Kind::Plain, None);
                options.set_own("type", s("language"));
                self.construct(c, vec![s("en"), V::Obj(options)])
            }
            "Intl.Locale" => self.construct(c, vec![s("en")]),
            "DataView" => {
                let buffer = self.construct(&self.native("ArrayBuffer"), vec![V::Num(8.0)]).ok()?;
                self.construct(c, vec![buffer])
            }
            "WeakRef" => self.construct(c, vec![V::Obj(O::new(Kind::Plain, None))]),
            _ => self.construct(c, Vec::new()),
        };
        made.ok().filter(|v| !matches!(v, V::Undef))
    }

    /// The built-in whose members `v` has, as JavaScript names it: `String.prototype`, `Intl`, `Array`.
    fn builtin_owner(&self, v: &V) -> Option<String> {
        let name = match v {
            V::Str(_) => "String.prototype",
            V::Num(_) => "Number.prototype",
            V::Bool(_) => "Boolean.prototype",
            V::Obj(o) => match &o.0.borrow().kind {
                Kind::Array(_) => "Array.prototype",
                Kind::Map(_) => "Map.prototype",
                Kind::Set(_) => "Set.prototype",
                Kind::Date(_) => "Date.prototype",
                Kind::Regex(..) => "RegExp.prototype",
                Kind::Promise(_) => "Promise.prototype",
                Kind::Symbol(_) => "Symbol.prototype",
                Kind::BigInt(_) => "BigInt.prototype",
                Kind::Wtf(_) => "String.prototype",
                // A built-in prototype or namespace (`Math`, `Intl`, `Array.prototype`).
                Kind::Builtin(n) => n,
                Kind::Prim(p) => return self.builtin_owner(p),
                // A global object or constructor (`Math`, `Intl`, `Array`, `Intl.Locale`) for its static members.
                Kind::Native(n, None) if !n.contains('.') || n.starts_with("Intl.") => {
                    if n.chars().next().is_some_and(|c| c.is_ascii_uppercase()) || *n == "console" {
                        return Some((*n).to_string());
                    }
                    return None;
                }
                _ => return None,
            },
            _ => return None,
        };
        Some(name.to_string())
    }

    /// `base.key(...)` where `base.key` is `found`, not a function. When `base` is a built-in value that has no
    /// such member, the render stops naming the member lyite does not implement, which no `catch` takes: a
    /// program that falls back on an error would otherwise render a page that differs from what it renders in
    /// JavaScript.
    pub(crate) fn not_a_method<T>(&self, o: &E, base: &V, key: &str, found: &V) -> R<T> {
        let what = written(o).unwrap_or_else(|| self.describe(base));
        if matches!(found, V::Undef) {
            if let Some(owner) = self.builtin_owner(base) {
                return self.unsupported(format!(
                    "{owner}.{key} is not implemented in lyite (called as {what}.{key})"
                ));
            }
        }
        self.type_error(format!("{what}.{key} is not a function"))
    }

    /// `f(...)` or `new f(...)` where `f` is `found`, not a function or a constructor (`kind`). When `f` reads a
    /// global or one of its members (`Intl.NumberFormat`) and finds nothing, the render stops naming it, as
    /// [`Interp::not_a_method`] does.
    pub(crate) fn not_callable<T>(&self, f: &E, found: &V, kind: &str) -> R<T> {
        if matches!(found, V::Undef) {
            if let Some(path) = global_path(f) {
                if path != "undefined" {
                    return self.unsupported(format!("{path} is not implemented in lyite"));
                }
            }
        }
        let what = written(f).unwrap_or_else(|| self.describe(found));
        self.type_error(format!("{what} is not a {kind}"))
    }
}

/// `Intl.NumberFormat` for code that reads a global (`{ k: 'global' }`) and then named properties of it.
fn global_path(e: &E) -> Option<String> {
    match e {
        E::Global { n } => Some(n.to_string()),
        E::Get { o, p, .. } => match &**p {
            E::Lit(Lit::Prim(V::Str(k))) => Some(format!("{}.{k}", global_path(o)?)),
            _ => None,
        },
        _ => None,
    }
}
