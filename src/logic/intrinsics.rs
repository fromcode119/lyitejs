//! The built-in objects as JavaScript code sees them: `String.prototype`, `Math`, `Object.defineProperty`. Each
//! is a real object, made the first time something reads it, whose own properties are the members the runtime
//! implements, with the attributes the language gives them, so code that inspects, patches or feature-tests a
//! built-in finds what it would find in JavaScript.
//!
//! Calling a method of a string, an array or a map does not look at these objects: the method is found by its
//! name (`builtins::method_for`), which is what the objects hold while no program has changed a built-in
//! prototype. Once one has (a polyfill, a test that patches `Array.prototype`), reads that reach the end of an
//! object's own prototype chain continue in the built-in prototype of its kind instead.

use crate::logic::jstr::Str;

use super::interp::{Callee, Ctl, Interp, R};
use super::value::{strict_eq, Kind, Slot, GONE, NO_CONFIG, NO_ENUM, NO_WRITE, O, V};

/// A method: writable and configurable, not enumerable.
pub(crate) const METHOD: u8 = NO_ENUM;
/// A function's `length` and `name`: configurable only.
pub(crate) const META: u8 = NO_ENUM | NO_WRITE;
/// A constant (`Math.PI`, a constructor's `prototype`): neither writable, enumerable nor configurable.
pub(crate) const FIXED: u8 = NO_ENUM | NO_WRITE | NO_CONFIG;

/// The built-in objects that are not functions: their prototypes and the namespaces.
pub fn is_builtin_object(name: &str) -> bool {
    matches!(
        name,
        "Object.prototype"
            | "Function.prototype"
            | "Array.prototype"
            | "String.prototype"
            | "Number.prototype"
            | "Boolean.prototype"
            | "Symbol.prototype"
            | "BigInt.prototype"
            | "Map.prototype"
            | "Set.prototype"
            | "WeakMap.prototype"
            | "WeakSet.prototype"
            | "RegExp.prototype"
            | "Date.prototype"
            | "Math"
            | "JSON"
            | "Reflect"
            | "Intl"
            | "Intl.NumberFormat.prototype"
            | "Intl.DateTimeFormat.prototype"
            | "Intl.PluralRules.prototype"
            | "Intl.RelativeTimeFormat.prototype"
            | "Intl.ListFormat.prototype"
            | "Intl.Segmenter.prototype"
            | "Intl.Collator.prototype"
            | "Intl.Locale.prototype"
            | "console"
    ) || super::typed::is_typed_object(name)
}

/// The error types, each a constructor with a prototype of its own above `Error.prototype`.
pub const ERROR_TYPES: &[&str] = &[
    "Error",
    "TypeError",
    "RangeError",
    "ReferenceError",
    "SyntaxError",
    "EvalError",
    "URIError",
    "AggregateError",
];

/// The `length` of a built-in function: the number of arguments it expects, as the language specifies it.
pub fn native_length(name: &str) -> Option<u8> {
    Some(match name {
        "Object" | "Function" | "Array" | "String" | "Number" | "Boolean" | "Promise" | "Error" | "TypeError"
        | "RangeError" | "ReferenceError" | "SyntaxError" | "EvalError" | "URIError" => 1,
        "AggregateError" | "Proxy" | "RegExp" | "URL" | "Proxy.revocable" => 2,
        "Proxy.revoke" => 0,
        "Date" | "Date.UTC" => 7,
        "Symbol" | "Map" | "Set" | "WeakMap" | "WeakSet" | "URLSearchParams" => 0,
        "Iterator" | "Iterator.concat" => 0,
        "BigInt" => 1,
        "BigInt.asIntN" | "BigInt.asUintN" => 2,
        "Iterator.from" | "GeneratorFunction" | "AsyncGeneratorFunction" => 1,
        "parseInt" => 2,
        "parseFloat" | "isNaN" | "isFinite" | "encodeURIComponent" | "encodeURI" | "decodeURIComponent"
        | "decodeURI" => 1,
        "Object.assign"
        | "Object.create"
        | "Object.setPrototypeOf"
        | "Object.defineProperties"
        | "Object.getOwnPropertyDescriptor"
        | "Object.is"
        | "Object.hasOwn" => 2,
        "Object.defineProperty" => 3,
        "Object.keys"
        | "Object.values"
        | "Object.entries"
        | "Object.fromEntries"
        | "Object.freeze"
        | "Object.seal"
        | "Object.isFrozen"
        | "Object.isSealed"
        | "Object.isExtensible"
        | "Object.preventExtensions"
        | "Object.getPrototypeOf"
        | "Object.getOwnPropertyNames"
        | "Object.getOwnPropertyDescriptors"
        | "Object.getOwnPropertySymbols" => 1,
        "Array.isArray" | "Array.from" | "Array.fromAsync" => 1,
        "Array.of" => 0,
        "String.fromCharCode" | "String.fromCodePoint" => 1,
        "Number.isFinite" | "Number.isNaN" | "Number.isInteger" | "Number.isSafeInteger" => 1,
        "Math.max" | "Math.min" | "Math.hypot" | "Math.pow" | "Math.atan2" | "Math.imul" => 2,
        "Math.random" => 0,
        n if n.starts_with("Math.") => 1,
        "JSON.parse" => 2,
        "JSON.stringify" => 3,
        "Date.now" => 0,
        "Date.parse" => 1,
        "Symbol.for" | "Symbol.keyFor" | "RegExp.escape" => 1,
        "Reflect.apply" | "Reflect.defineProperty" | "Reflect.set" => 3,
        "Reflect.construct"
        | "Reflect.deleteProperty"
        | "Reflect.get"
        | "Reflect.getOwnPropertyDescriptor"
        | "Reflect.has"
        | "Reflect.setPrototypeOf" => 2,
        "Reflect.getPrototypeOf" | "Reflect.isExtensible" | "Reflect.ownKeys" | "Reflect.preventExtensions" => 1,
        "Promise.all" | "Promise.allSettled" | "Promise.any" | "Promise.race" | "Promise.reject"
        | "Promise.resolve" => 1,
        "promise.then" => 2,
        "promise.resolve-fn" | "promise.reject-fn" => 1,
        "promise.catch" | "promise.finally" => 1,
        "Intl.getCanonicalLocales" | "Intl.NumberFormat.supportedLocalesOf" | "intl.nf.formatToParts" => 1,
        "Intl.NumberFormat" | "intl.nf.resolvedOptions" | "intl.nf.format.get" => 0,
        "intl.nf.formatRange" | "intl.nf.formatRangeToParts" => 2,
        "intl.nf.format" => 1,
        "Intl.DateTimeFormat.supportedLocalesOf" | "intl.dtf.formatToParts" => 1,
        "Intl.DateTimeFormat" | "intl.dtf.resolvedOptions" | "intl.dtf.format.get" => 0,
        "intl.dtf.format" => 1,
        "intl.dtf.formatRange" | "intl.dtf.formatRangeToParts" => 2,
        "Intl.PluralRules" | "intl.pr.resolvedOptions" => 0,
        "Intl.PluralRules.supportedLocalesOf" | "intl.pr.select" => 1,
        "intl.pr.selectRange" => 2,
        "Intl.RelativeTimeFormat" | "intl.rtf.resolvedOptions" => 0,
        "Intl.RelativeTimeFormat.supportedLocalesOf" => 1,
        "intl.rtf.format" | "intl.rtf.formatToParts" => 2,
        "Intl.ListFormat" | "intl.lf.resolvedOptions" => 0,
        "Intl.Segmenter" | "intl.seg.resolvedOptions" => 0,
        "Intl.Segmenter.supportedLocalesOf" | "intl.seg.segment" | "intl.segs.containing" => 1,
        "intl.segs.iterator" | "intl.segit.next" => 0,
        "Intl.ListFormat.supportedLocalesOf" | "intl.lf.format" | "intl.lf.formatToParts" => 1,
        "Intl.Collator" | "intl.col.resolvedOptions" | "intl.col.compare.get" => 0,
        "Intl.Collator.supportedLocalesOf" => 1,
        "intl.col.compare" => 2,
        "console.log" => 0,
        "o.hasOwnProperty" | "o.isPrototypeOf" | "o.propertyIsEnumerable" => 1,
        "o.toString" | "o.toLocaleString" | "o.valueOf" => 0,
        "f.call" | "f.bind" => 1,
        "f.apply" => 2,
        "f.toString" => 0,
        "b.toString" | "b.valueOf" | "e.toString" | "sym.toString" | "sym.valueOf" | "sym.description" => 0,
        "map.size" | "set.size" | "species" => 0,
        n if n.starts_with("re.get.") => 0,
        "map.get" | "map.has" | "map.delete" | "map.forEach" | "set.add" | "set.has" | "set.delete" | "set.forEach" => {
            1
        }
        "map.set" => 2,
        "map.clear" | "map.keys" | "map.values" | "map.entries" | "set.clear" | "set.keys" | "set.values"
        | "set.entries" => 0,
        "re.exec" | "re.test" => 1,
        "re.toString" | "re.next" | "re.self" => 0,
        "re.@@Symbol.replace" | "re.@@Symbol.split" => 2,
        n if n.starts_with("re.@@Symbol.") => 1,
        "n.toFixed" | "n.toString" | "n.toPrecision" => 1,
        "n.toLocaleString" | "n.valueOf" => 0,
        "d.toJSON" | "d.setDate" | "d.setTime" | "d.setMilliseconds" => 1,
        "d.setHours" => 4,
        "d.setMonth" | "d.setSeconds" => 2,
        "d.setFullYear" | "d.setMinutes" => 3,
        n if n.starts_with("d.") => 0,
        "s.replace" | "s.replaceAll" | "s.slice" | "s.split" | "s.substring" | "s.substr" => 2,
        "s.normalize"
        | "s.isWellFormed"
        | "s.toWellFormed"
        | "s.toLowerCase"
        | "s.toUpperCase"
        | "s.toLocaleLowerCase"
        | "s.toLocaleUpperCase"
        | "s.toString"
        | "s.trim"
        | "s.trimStart"
        | "s.trimEnd"
        | "s.valueOf" => 0,
        n if n.starts_with("s.") => 1,
        "a.slice" | "a.splice" | "a.with" => 2,
        "a.entries" | "a.flat" | "a.keys" | "a.pop" | "a.reverse" | "a.shift" | "a.toReversed" | "a.toString"
        | "a.toLocaleString" | "a.values" => 0,
        n if n.starts_with("a.") => 1,
        n => return super::typed::native_length(n),
    })
}

/// The name a built-in function has: the last part of its own (`a.map` is `map`).
pub(crate) fn short_name(name: &'static str) -> &'static str {
    match name {
        "map.size" | "set.size" => "get size",
        "species" => "get [Symbol.species]",
        n if n.starts_with("re.get.") => match n {
            "re.get.source" => "get source",
            "re.get.flags" => "get flags",
            "re.get.global" => "get global",
            "re.get.ignoreCase" => "get ignoreCase",
            "re.get.multiline" => "get multiline",
            "re.get.sticky" => "get sticky",
            "re.get.unicode" => "get unicode",
            "re.get.dotAll" => "get dotAll",
            "re.get.hasIndices" => "get hasIndices",
            _ => "get unicodeSets",
        },
        "sym.description" => "get description",
        "intl.nf.format.get" | "intl.dtf.format.get" => "get format",
        "intl.col.compare.get" => "get compare",
        // The functions that resolve or reject a promise have no name.
        "promise.resolve-fn" | "promise.reject-fn" => "",
        "re.@@Symbol.match" => "[Symbol.match]",
        "re.@@Symbol.matchAll" => "[Symbol.matchAll]",
        "re.@@Symbol.replace" => "[Symbol.replace]",
        "re.@@Symbol.search" => "[Symbol.search]",
        "re.@@Symbol.split" => "[Symbol.split]",
        "re.self" => "[Symbol.iterator]",
        _ => name.rsplit('.').next().unwrap_or(name),
    }
}

/// Members of a built-in prototype as `builtins` names them (`a.map`), with the key each is under.
fn members(list: &'static [&'static str]) -> impl Iterator<Item = (&'static str, &'static str)> {
    list.iter().map(|n| (n.split_once('.').map_or(*n, |(_, m)| m), *n))
}

/// Puts a data property with these attributes.
pub(crate) fn put(o: &O, key: &str, v: V, bits: u8) {
    let mut d = o.0.borrow_mut();
    d.props.insert(super::props::intern(key), Slot::Data(v));
    d.set_attr(key, bits);
}

/// SameValue: `===` except that NaN is itself and +0 is not -0.
pub fn same_value(a: &V, b: &V) -> bool {
    match (a, b) {
        (V::Num(x), V::Num(y)) => {
            (x.is_nan() && y.is_nan()) || (x == y && x.is_sign_negative() == y.is_sign_negative())
        }
        _ => strict_eq(a, b),
    }
}

/// A property descriptor as `Object.defineProperty` takes it: each field present or not.
#[derive(Default, Clone)]
pub struct Desc {
    pub value: Option<V>,
    pub writable: Option<bool>,
    pub get: Option<V>,
    pub set: Option<V>,
    pub enumerable: Option<bool>,
    pub configurable: Option<bool>,
}

impl Desc {
    fn is_accessor(&self) -> bool {
        self.get.is_some() || self.set.is_some()
    }
    fn is_data(&self) -> bool {
        self.value.is_some() || self.writable.is_some()
    }
}

/// Whether `v` is an object in the language's sense: a symbol or a BigInt is a primitive.
pub fn is_object(v: &V) -> bool {
    matches!(v, V::Obj(o) if !matches!(o.0.borrow().kind, Kind::Symbol(_) | Kind::BigInt(_) | Kind::Wtf(_)))
}

/// An accessor's function, or `None` for `undefined`.
fn func(v: &Option<V>) -> Option<V> {
    v.clone().filter(|f| !matches!(f, V::Undef))
}

impl Interp<'_> {
    // ---- making the built-in objects ------------------------------------------------------------------------

    /// Gives a built-in object just made (`native`) its own properties.
    pub(crate) fn realize(&self, name: &'static str, o: &O) {
        if let Some(len) = native_length(name) {
            put(o, "length", V::Num(len as f64), META);
            put(o, "name", V::str(short_name(name)), META);
        }
        if self.realize_typed(name, o) {
            return;
        }
        let b = super::builtins::lists();
        match name {
            "Object" => self.ctor(
                o,
                "Object.prototype",
                &[
                    "Object.keys",
                    "Object.values",
                    "Object.entries",
                    "Object.assign",
                    "Object.fromEntries",
                    "Object.freeze",
                    "Object.seal",
                    "Object.preventExtensions",
                    "Object.isFrozen",
                    "Object.isSealed",
                    "Object.isExtensible",
                    "Object.create",
                    "Object.getPrototypeOf",
                    "Object.setPrototypeOf",
                    "Object.defineProperty",
                    "Object.defineProperties",
                    "Object.getOwnPropertyNames",
                    "Object.getOwnPropertySymbols",
                    "Object.getOwnPropertyDescriptor",
                    "Object.getOwnPropertyDescriptors",
                    "Object.is",
                    "Object.hasOwn",
                ],
            ),
            "Function" => self.ctor(o, "Function.prototype", &[]),
            "Array" => self.ctor(
                o,
                "Array.prototype",
                &["Array.isArray", "Array.from", "Array.fromAsync", "Array.of"],
            ),
            "String" => self.ctor(o, "String.prototype", &["String.fromCharCode", "String.fromCodePoint"]),
            "Boolean" => self.ctor(o, "Boolean.prototype", &[]),
            "Number" => {
                self.ctor(
                    o,
                    "Number.prototype",
                    &[
                        "Number.isFinite",
                        "Number.isNaN",
                        "Number.isInteger",
                        "Number.isSafeInteger",
                    ],
                );
                put(o, "parseFloat", self.native("parseFloat"), METHOD);
                put(o, "parseInt", self.native("parseInt"), METHOD);
                for (k, x) in [
                    ("MAX_SAFE_INTEGER", 9007199254740991.0),
                    ("MIN_SAFE_INTEGER", -9007199254740991.0),
                    ("EPSILON", f64::EPSILON),
                    ("MAX_VALUE", f64::MAX),
                    ("MIN_VALUE", 5e-324),
                    ("POSITIVE_INFINITY", f64::INFINITY),
                    ("NEGATIVE_INFINITY", f64::NEG_INFINITY),
                    ("NaN", f64::NAN),
                ] {
                    put(o, k, V::Num(x), FIXED);
                }
            }
            "BigInt" => self.ctor(o, "BigInt.prototype", &["BigInt.asIntN", "BigInt.asUintN"]),
            "Symbol" => {
                self.ctor(o, "Symbol.prototype", &["Symbol.for"]);
                for k in [
                    "iterator",
                    "asyncIterator",
                    "toPrimitive",
                    "toStringTag",
                    "hasInstance",
                    "species",
                    "isConcatSpreadable",
                    "unscopables",
                    "match",
                    "matchAll",
                    "replace",
                    "search",
                    "split",
                ] {
                    let sym = O::new(Kind::Symbol(Str::from(format!("Symbol.{k}"))), None);
                    put(o, k, V::Obj(sym), FIXED);
                }
            }
            "Map" => self.ctor(o, "Map.prototype", &[]),
            "Set" => self.ctor(o, "Set.prototype", &[]),
            "WeakMap" => self.ctor(o, "WeakMap.prototype", &[]),
            "WeakSet" => self.ctor(o, "WeakSet.prototype", &[]),
            "RegExp" => self.ctor(o, "RegExp.prototype", &["RegExp.escape"]),
            "Date" => self.ctor(o, "Date.prototype", &["Date.now", "Date.parse", "Date.UTC"]),
            "Proxy" => put(o, "revocable", self.native("Proxy.revocable"), METHOD),
            "Iterator" => {
                put(o, "prototype", V::Obj(self.iterator_prototype()), FIXED);
                put(o, "from", self.native("Iterator.from"), METHOD);
                put(o, "concat", self.native("Iterator.concat"), METHOD);
            }
            "Promise" => {
                let p = self.promise_prototype();
                put(o, "prototype", V::Obj(p.clone()), FIXED);
                for n in [
                    "Promise.resolve",
                    "Promise.reject",
                    "Promise.all",
                    "Promise.allSettled",
                    "Promise.race",
                    "Promise.any",
                ] {
                    put(o, short_name(n), self.native(n), METHOD);
                }
                let mut d = p.0.borrow_mut();
                if !d.props.contains_key("constructor") {
                    d.props
                        .insert(super::props::intern("constructor"), Slot::Data(V::Obj(o.clone())));
                    for k in ["constructor", "then", "catch", "finally"] {
                        d.set_attr(k, METHOD);
                    }
                }
            }
            n if ERROR_TYPES.contains(&n) => {
                if let Some(p) = self.error_prototype(n) {
                    put(o, "prototype", V::Obj(p), FIXED);
                }
                if n != "Error" {
                    o.0.borrow_mut().proto = Some(self.native("Error").obj().cloned().expect("an object"));
                }
            }
            "Object.prototype" => {
                o.0.borrow_mut().set_bare(true);
                self.proto_members(o, "Object", None, b.object);
            }
            "Function.prototype" => {
                self.proto_members(o, "Function", Some("Object.prototype"), b.function);
                put(o, "length", V::Num(0.0), META);
                put(o, "name", V::str(""), META);
            }
            "Array.prototype" => {
                self.proto_members(o, "Array", Some("Object.prototype"), b.array);
                put(o, "length", V::Num(0.0), NO_ENUM | NO_CONFIG);
                put(o, "@@Symbol.iterator", self.native("a.values"), METHOD);
            }
            "String.prototype" => {
                self.proto_members(o, "String", Some("Object.prototype"), b.string);
                put(o, "length", V::Num(0.0), FIXED);
                self.builtin_method(o, "@@Symbol.iterator", "list.string", 0);
            }
            "Number.prototype" => self.proto_members(o, "Number", Some("Object.prototype"), b.number),
            "Boolean.prototype" => {
                self.proto_members(o, "Boolean", Some("Object.prototype"), &["b.toString", "b.valueOf"])
            }
            "BigInt.prototype" => {
                self.proto_members(
                    o,
                    "BigInt",
                    Some("Object.prototype"),
                    &["bigint.toString", "bigint.valueOf"],
                );
                put(o, "@@Symbol.toStringTag", V::str("BigInt"), NO_ENUM | NO_WRITE);
            }
            "Symbol.prototype" => {
                self.proto_members(o, "Symbol", Some("Object.prototype"), &["sym.toString", "sym.valueOf"]);
                self.getter(o, "description", "sym.description");
                put(o, "@@Symbol.toStringTag", V::str("Symbol"), NO_ENUM | NO_WRITE);
            }
            "Map.prototype" => {
                self.proto_members(o, "Map", Some("Object.prototype"), b.map);
                self.getter(o, "size", "map.size");
                put(o, "@@Symbol.iterator", self.native("map.entries"), METHOD);
                put(o, "@@Symbol.toStringTag", V::str("Map"), NO_ENUM | NO_WRITE);
            }
            "Set.prototype" => {
                self.proto_members(o, "Set", Some("Object.prototype"), b.set);
                self.getter(o, "size", "set.size");
                put(o, "keys", self.native("set.values"), METHOD);
                put(o, "@@Symbol.iterator", self.native("set.values"), METHOD);
                put(o, "@@Symbol.toStringTag", V::str("Set"), NO_ENUM | NO_WRITE);
            }
            "WeakMap.prototype" => {
                self.proto_members(
                    o,
                    "WeakMap",
                    Some("Object.prototype"),
                    &["map.get", "map.set", "map.has", "map.delete"],
                );
                put(o, "@@Symbol.toStringTag", V::str("WeakMap"), NO_ENUM | NO_WRITE);
            }
            "WeakSet.prototype" => {
                self.proto_members(
                    o,
                    "WeakSet",
                    Some("Object.prototype"),
                    &["set.add", "set.has", "set.delete"],
                );
                put(o, "@@Symbol.toStringTag", V::str("WeakSet"), NO_ENUM | NO_WRITE);
            }
            "RegExp.prototype" => {
                self.proto_members(o, "RegExp", Some("Object.prototype"), b.regex);
                for (k, n) in REGEX_GETTERS {
                    self.getter(o, k, n);
                }
            }
            "Date.prototype" => self.proto_members(o, "Date", Some("Object.prototype"), b.date),
            "Math" => {
                self.namespace_of(o, "Math");
                use std::f64::consts as c;
                for (k, x) in [
                    ("E", c::E),
                    ("LN10", c::LN_10),
                    ("LN2", c::LN_2),
                    ("LOG10E", c::LOG10_E),
                    ("LOG2E", c::LOG2_E),
                    ("PI", c::PI),
                    ("SQRT1_2", c::FRAC_1_SQRT_2),
                    ("SQRT2", c::SQRT_2),
                ] {
                    put(o, k, V::Num(x), FIXED);
                }
                for n in MATH {
                    put(o, short_name(n), self.native(n), METHOD);
                }
            }
            "JSON" => {
                self.namespace_of(o, "JSON");
                put(o, "parse", self.native("JSON.parse"), METHOD);
                put(o, "stringify", self.native("JSON.stringify"), METHOD);
            }
            "Reflect" => {
                self.namespace_of(o, "Reflect");
                for n in REFLECT {
                    put(o, short_name(n), self.native(n), METHOD);
                }
            }
            "Intl" => {
                self.namespace_of(o, "Intl");
                put(
                    o,
                    "getCanonicalLocales",
                    self.native("Intl.getCanonicalLocales"),
                    METHOD,
                );
                put(o, "DisplayNames", self.native("Intl.DisplayNames"), METHOD);
                put(o, "Locale", self.native("Intl.Locale"), METHOD);
                put(o, "NumberFormat", self.native("Intl.NumberFormat"), METHOD);
                put(o, "DateTimeFormat", self.native("Intl.DateTimeFormat"), METHOD);
                put(o, "PluralRules", self.native("Intl.PluralRules"), METHOD);
                put(o, "RelativeTimeFormat", self.native("Intl.RelativeTimeFormat"), METHOD);
                put(o, "ListFormat", self.native("Intl.ListFormat"), METHOD);
                put(o, "Segmenter", self.native("Intl.Segmenter"), METHOD);
                put(o, "Collator", self.native("Intl.Collator"), METHOD);
            }
            "Intl.Collator" => self.ctor(o, "Intl.Collator.prototype", &["Intl.Collator.supportedLocalesOf"]),
            "Intl.Collator.prototype" => {
                o.0.borrow_mut().proto = self.native("Object.prototype").obj().cloned();
                put(o, "constructor", self.native("Intl.Collator"), METHOD);
                self.getter(o, "compare", "intl.col.compare.get");
                put(o, "resolvedOptions", self.native("intl.col.resolvedOptions"), METHOD);
                put(o, "@@Symbol.toStringTag", V::str("Intl.Collator"), NO_ENUM | NO_WRITE);
            }
            "Intl.Segmenter" => self.ctor(o, "Intl.Segmenter.prototype", &["Intl.Segmenter.supportedLocalesOf"]),
            "Intl.Segmenter.prototype" => {
                o.0.borrow_mut().proto = self.native("Object.prototype").obj().cloned();
                put(o, "constructor", self.native("Intl.Segmenter"), METHOD);
                put(o, "segment", self.native("intl.seg.segment"), METHOD);
                put(o, "resolvedOptions", self.native("intl.seg.resolvedOptions"), METHOD);
                put(o, "@@Symbol.toStringTag", V::str("Intl.Segmenter"), NO_ENUM | NO_WRITE);
            }
            "Intl.ListFormat" => self.ctor(o, "Intl.ListFormat.prototype", &["Intl.ListFormat.supportedLocalesOf"]),
            "Intl.ListFormat.prototype" => {
                o.0.borrow_mut().proto = self.native("Object.prototype").obj().cloned();
                put(o, "constructor", self.native("Intl.ListFormat"), METHOD);
                put(o, "format", self.native("intl.lf.format"), METHOD);
                put(o, "formatToParts", self.native("intl.lf.formatToParts"), METHOD);
                put(o, "resolvedOptions", self.native("intl.lf.resolvedOptions"), METHOD);
                put(o, "@@Symbol.toStringTag", V::str("Intl.ListFormat"), NO_ENUM | NO_WRITE);
            }
            "Intl.RelativeTimeFormat" => self.ctor(
                o,
                "Intl.RelativeTimeFormat.prototype",
                &["Intl.RelativeTimeFormat.supportedLocalesOf"],
            ),
            "Intl.RelativeTimeFormat.prototype" => {
                o.0.borrow_mut().proto = self.native("Object.prototype").obj().cloned();
                put(o, "constructor", self.native("Intl.RelativeTimeFormat"), METHOD);
                put(o, "format", self.native("intl.rtf.format"), METHOD);
                put(o, "formatToParts", self.native("intl.rtf.formatToParts"), METHOD);
                put(o, "resolvedOptions", self.native("intl.rtf.resolvedOptions"), METHOD);
                put(
                    o,
                    "@@Symbol.toStringTag",
                    V::str("Intl.RelativeTimeFormat"),
                    NO_ENUM | NO_WRITE,
                );
            }
            "Intl.PluralRules" => self.ctor(
                o,
                "Intl.PluralRules.prototype",
                &["Intl.PluralRules.supportedLocalesOf"],
            ),
            "Intl.PluralRules.prototype" => {
                o.0.borrow_mut().proto = self.native("Object.prototype").obj().cloned();
                put(o, "constructor", self.native("Intl.PluralRules"), METHOD);
                put(o, "select", self.native("intl.pr.select"), METHOD);
                put(o, "selectRange", self.native("intl.pr.selectRange"), METHOD);
                put(o, "resolvedOptions", self.native("intl.pr.resolvedOptions"), METHOD);
                put(
                    o,
                    "@@Symbol.toStringTag",
                    V::str("Intl.PluralRules"),
                    NO_ENUM | NO_WRITE,
                );
            }
            "Intl.DateTimeFormat" => self.ctor(
                o,
                "Intl.DateTimeFormat.prototype",
                &["Intl.DateTimeFormat.supportedLocalesOf"],
            ),
            "Intl.DateTimeFormat.prototype" => {
                o.0.borrow_mut().proto = self.native("Object.prototype").obj().cloned();
                put(o, "constructor", self.native("Intl.DateTimeFormat"), METHOD);
                self.getter(o, "format", "intl.dtf.format.get");
                put(o, "formatToParts", self.native("intl.dtf.formatToParts"), METHOD);
                put(o, "resolvedOptions", self.native("intl.dtf.resolvedOptions"), METHOD);
                put(o, "formatRange", self.native("intl.dtf.formatRange"), METHOD);
                put(
                    o,
                    "formatRangeToParts",
                    self.native("intl.dtf.formatRangeToParts"),
                    METHOD,
                );
                put(
                    o,
                    "@@Symbol.toStringTag",
                    V::str("Intl.DateTimeFormat"),
                    NO_ENUM | NO_WRITE,
                );
            }
            "Intl.NumberFormat" => self.ctor(
                o,
                "Intl.NumberFormat.prototype",
                &["Intl.NumberFormat.supportedLocalesOf"],
            ),
            "Intl.Locale" => put(o, "prototype", self.native("Intl.Locale.prototype"), FIXED),
            "Intl.Locale.prototype" => {
                o.0.borrow_mut().proto = self.native("Object.prototype").obj().cloned();
                put(o, "constructor", self.native("Intl.Locale"), METHOD);
                for key in ["baseName", "language", "region", "script"] {
                    let getter: &'static str = match key {
                        "baseName" => "intl.locale.baseName",
                        "language" => "intl.locale.language",
                        "region" => "intl.locale.region",
                        _ => "intl.locale.script",
                    };
                    self.getter(o, key, getter);
                }
                put(o, "maximize", self.native("intl.locale.maximize"), METHOD);
                put(o, "toString", self.native("intl.locale.toString"), METHOD);
                put(o, "@@Symbol.toStringTag", V::str("Intl.Locale"), NO_ENUM | NO_WRITE);
            }
            "Intl.NumberFormat.prototype" => {
                o.0.borrow_mut().proto = self.native("Object.prototype").obj().cloned();
                put(o, "constructor", self.native("Intl.NumberFormat"), METHOD);
                self.getter(o, "format", "intl.nf.format.get");
                put(o, "formatToParts", self.native("intl.nf.formatToParts"), METHOD);
                put(o, "resolvedOptions", self.native("intl.nf.resolvedOptions"), METHOD);
                put(o, "formatRange", self.native("intl.nf.formatRange"), METHOD);
                put(
                    o,
                    "formatRangeToParts",
                    self.native("intl.nf.formatRangeToParts"),
                    METHOD,
                );
                put(
                    o,
                    "@@Symbol.toStringTag",
                    V::str("Intl.NumberFormat"),
                    NO_ENUM | NO_WRITE,
                );
            }
            "console" => {
                o.0.borrow_mut().proto = self.native("Object.prototype").obj().cloned();
                for k in ["log", "info", "warn", "error", "debug"] {
                    put(o, k, self.native("console.log"), NO_ENUM);
                }
            }
            _ => {}
        }
    }

    /// A namespace object: above it `Object.prototype`, and the name `Object.prototype.toString` gives it.
    fn namespace_of(&self, o: &O, tag: &str) {
        o.0.borrow_mut().proto = self.native("Object.prototype").obj().cloned();
        put(o, "@@Symbol.toStringTag", V::str(tag), NO_ENUM | NO_WRITE);
    }

    /// A constructor's `prototype` and static methods.
    fn ctor(&self, o: &O, proto: &'static str, statics: &[&'static str]) {
        put(o, "prototype", self.native(proto), FIXED);
        if matches!(
            proto,
            "Array.prototype" | "Map.prototype" | "Set.prototype" | "RegExp.prototype"
        ) {
            self.getter(o, "@@Symbol.species", "species");
        }
        for n in statics {
            put(o, short_name(n), self.native(n), METHOD);
        }
    }

    /// A prototype's `constructor`, methods and own prototype.
    fn proto_members(&self, o: &O, ctor: &'static str, parent: Option<&'static str>, list: &'static [&'static str]) {
        if let Some(p) = parent {
            o.0.borrow_mut().proto = self.native(p).obj().cloned();
        }
        put(o, "constructor", self.native(ctor), METHOD);
        for (key, n) in members(list) {
            if !o.0.borrow().props.contains_key(key) {
                put(o, key, self.native(n), METHOD);
            }
        }
    }

    /// An accessor property with only a getter, as the built-in prototypes have them (`Map.prototype.size`).
    fn getter(&self, o: &O, key: &str, native: &'static str) {
        let mut d = o.0.borrow_mut();
        d.props.insert(
            super::props::intern(key),
            Slot::Accessor(Some(self.native(native)), None),
        );
        d.set_attr(key, NO_ENUM);
    }

    /// The built-in prototype an object of this kind inherits from when it has no prototype of its own.
    pub(crate) fn kind_proto(kind: &Kind) -> Option<&'static str> {
        Some(match kind {
            Kind::Array(_) => "Array.prototype",
            Kind::Func(_) | Kind::Native(..) | Kind::Class(_) | Kind::Bound(..) => "Function.prototype",
            Kind::Map(_) => "Map.prototype",
            Kind::Set(_) => "Set.prototype",
            Kind::Regex(..) => "RegExp.prototype",
            Kind::Date(_) => "Date.prototype",
            Kind::Symbol(_) => "Symbol.prototype",
            Kind::BigInt(_) => "BigInt.prototype",
            Kind::Wtf(_) => "String.prototype",
            Kind::Prim(v) if super::bigint::is_bigint(v) => "BigInt.prototype",
            Kind::Prim(V::Str(_)) => "String.prototype",
            Kind::Prim(V::Num(_)) => "Number.prototype",
            Kind::Prim(V::Bool(_)) => "Boolean.prototype",
            Kind::Builtin(_) | Kind::Proxy(..) => return None,
            Kind::Bytes(b) => match &**b {
                super::typed::Bytes::Buffer(_) => "ArrayBuffer.prototype",
                super::typed::Bytes::Array(v) => v.ty.proto(),
                super::typed::Bytes::Data(_) => "DataView.prototype",
            },
            _ => "Object.prototype",
        })
    }

    /// A built-in object by name, as an object.
    fn intrinsic(&self, name: &'static str) -> O {
        self.native(name).obj().cloned().expect("a built-in object")
    }

    /// `Object.getPrototypeOf(o)` for an object that is not a proxy.
    pub(crate) fn proto_of(&self, o: &O) -> Option<O> {
        let name = {
            let d = o.0.borrow();
            if let Some(p) = &d.proto {
                return Some(p.clone());
            }
            if d.bare() {
                return None;
            }
            Interp::kind_proto(&d.kind)?
        };
        Some(self.intrinsic(name))
    }

    /// The prototype a primitive's wrapper would have.
    fn prim_proto(v: &V) -> Option<&'static str> {
        match v {
            V::Str(_) => Some("String.prototype"),
            V::Num(_) => Some("Number.prototype"),
            V::Bool(_) => Some("Boolean.prototype"),
            _ => None,
        }
    }

    /// Whether a built-in prototype has been changed: from then on, what objects inherit is read from the
    /// prototypes themselves.
    #[inline]
    fn patched(&self) -> bool {
        self.patched.get()
    }

    /// Notes that `o` is being changed, which matters when it is a built-in prototype.
    #[inline]
    pub(crate) fn touch(&self, kind: &Kind) {
        if let Kind::Builtin(n) = kind {
            if n.ends_with(".prototype") {
                self.patched.set(true);
                self.proto_epoch.set(self.proto_epoch.get() + 1);
            }
        }
    }

    /// Reads `key` along `start` and the prototypes above it.
    fn read_chain(&self, start: O, key: &str, receiver: &V) -> R<Option<V>> {
        let mut c = start;
        loop {
            let next = {
                let d = c.0.borrow();
                match d.props.get(key) {
                    Some(Slot::Data(v)) => return Ok(Some(v.clone())),
                    Some(Slot::Accessor(Some(g), _)) => {
                        let g = g.clone();
                        drop(d);
                        return self.call(&g, receiver.clone(), vec![]).map(Some);
                    }
                    Some(Slot::Accessor(None, _)) => return Ok(Some(V::Undef)),
                    None => d.proto.clone(),
                }
            };
            match next {
                Some(p) => c = p,
                None => return Ok(None),
            }
        }
    }

    /// What an object inherits under `key` from the built-in prototype of its kind, once the lookup has gone
    /// through `last`, the end of its own prototype chain.
    pub(crate) fn inherited(&self, last: &O, key: &str, receiver: &V) -> R<V> {
        Ok(match self.inherited_callee(last, key, receiver)? {
            Callee::Native(n) => self.native(n),
            Callee::Value(v) => v,
        })
    }

    /// [`Interp::inherited`] for a call, which needs no function object for a built-in method.
    #[inline]
    pub(crate) fn inherited_callee(&self, last: &O, key: &str, receiver: &V) -> R<Callee> {
        let name = {
            // SAFETY: reads the kind and the prototype; runs nothing while the borrow lives.
            let d = unsafe { last.0.peek() };
            if d.bare() || d.proto.is_some() {
                return Ok(Callee::Value(V::Undef));
            }
            if !self.patched() && !needs_prototype(key) {
                let found = super::builtins::kind_method(&d.kind, key);
                return Ok(found.map_or(Callee::Value(V::Undef), Callee::Native));
            }
            match Interp::kind_proto(&d.kind) {
                Some(n) => n,
                None => return Ok(Callee::Value(V::Undef)),
            }
        };
        Ok(Callee::Value(
            self.read_chain(self.intrinsic(name), key, receiver)?
                .unwrap_or(V::Undef),
        ))
    }

    /// What a string, number or boolean has under `key` from its prototype.
    pub(crate) fn prim_member(&self, v: &V, key: &str) -> R<V> {
        if !self.patched() && !needs_prototype(key) {
            return Ok(super::builtins::method_for(v, key).map_or(V::Undef, |n| self.native(n)));
        }
        let Some(name) = Interp::prim_proto(v) else {
            return Ok(V::Undef);
        };
        Ok(self.read_chain(self.intrinsic(name), key, v)?.unwrap_or(V::Undef))
    }

    /// Whether a method call on a primitive can find its method by name alone.
    #[inline]
    pub(crate) fn prim_fast(&self) -> bool {
        !self.patched()
    }

    /// Whether an object whose own prototype chain ends at `last` inherits `key` from a built-in prototype.
    pub(crate) fn inherits(&self, last: &O, key: &str) -> bool {
        let name = {
            // SAFETY: reads the kind and the prototype; runs nothing while the borrow lives.
            let d = unsafe { last.0.peek() };
            if d.bare() || d.proto.is_some() {
                return false;
            }
            if !self.patched() && !needs_prototype(key) {
                return super::builtins::kind_method(&d.kind, key).is_some();
            }
            match Interp::kind_proto(&d.kind) {
                Some(n) => n,
                None => return false,
            }
        };
        let mut cur = Some(self.intrinsic(name));
        while let Some(c) = cur {
            if c.0.borrow().props.contains_key(key) {
                return true;
            }
            cur = c.0.borrow().proto.clone();
        }
        false
    }

    /// A setter a built-in prototype has for `key`, once the chain of `last` had none.
    #[inline]
    pub(crate) fn inherited_setter(&self, last: &O, key: &str) -> Option<Option<V>> {
        if !self.patched() {
            return None;
        }
        self.inherited_setter_slow(last, key)
    }

    #[inline(never)]
    fn inherited_setter_slow(&self, last: &O, key: &str) -> Option<Option<V>> {
        let name = {
            // SAFETY: reads the kind and the prototype; runs nothing while the borrow lives.
            let d = unsafe { last.0.peek() };
            if d.bare() || d.proto.is_some() {
                return None;
            }
            Interp::kind_proto(&d.kind)?
        };
        let mut cur = Some(self.intrinsic(name));
        while let Some(c) = cur {
            if let Some(Slot::Accessor(_, s)) = c.0.borrow().props.get(key) {
                return Some(s.clone());
            }
            cur = c.0.borrow().proto.clone();
        }
        None
    }

    // ---- own properties ---------------------------------------------------------------------------------------

    /// An own property of `o` and its attributes, including those an object of its kind has without storing
    /// them: an array's items and `length`, a function's `length` and `name`, a class's `prototype`.
    pub(crate) fn own_property(&self, o: &O, key: &str) -> R<Option<(Slot, u8)>> {
        // A function's `prototype` is made when it is first read.
        let unmade = key == "prototype" && {
            let d = o.0.borrow();
            matches!(&d.kind, Kind::Func(c) if !c.func.arrow && !c.func.method && !c.func.is_async && !c.func.gen)
                && !d.props.contains_key("prototype")
                && d.stored_attr("prototype") & GONE == 0
        };
        if unmade {
            self.get_str(&V::Obj(o.clone()), "prototype")?;
        }
        // A bound function's `name` and `length` come from the function it calls.
        let bound = match &o.0.borrow().kind {
            Kind::Bound(b) if matches!(key, "name" | "length") => Some((b.0.clone(), b.2.len())),
            _ => None,
        };
        if let Some((t, n)) = bound {
            let d = o.0.borrow();
            let gone = d.attrs.is_some() && d.stored_attr(key) & GONE != 0;
            if !d.props.contains_key(key) && !gone {
                drop(d);
                let v = if key == "name" {
                    let name = match self.get_str(&t, "name")? {
                        V::Str(s) => s,
                        _ => Str::from(""),
                    };
                    V::Str(Str::from(format!("bound {name}")))
                } else {
                    let len = match self.get_str(&t, "length")? {
                        V::Num(x) if x.is_finite() => (x.trunc() - n as f64).max(0.0),
                        V::Num(x) if x == f64::INFINITY => x,
                        _ => 0.0,
                    };
                    V::Num(len)
                };
                return Ok(Some((Slot::Data(v), META)));
            }
        }
        let mut d = o.0.borrow();
        if matches!(d.kind, Kind::Bytes(_)) {
            drop(d);
            if let Some(found) = self.typed_has(o, key) {
                return Ok(found.then(|| (Slot::Data(self.typed_get(o, key).unwrap_or(V::Undef)), 0)));
            }
            d = o.0.borrow();
        }
        if let Some(slot) = d.props.get(key) {
            let mut bits = d.attr(key) & !(GONE | super::value::ITEM_ACCESSOR);
            if matches!(slot, Slot::Accessor(..)) {
                bits &= !NO_WRITE;
            }
            return Ok(Some((slot.clone(), bits)));
        }
        let frozen = if d.frozen() { NO_WRITE | NO_CONFIG } else { 0 };
        let gone = d.attrs.is_some() && d.stored_attr(key) & GONE != 0;
        Ok(match &d.kind {
            Kind::Array(items) => {
                if key == "length" {
                    let bits = NO_ENUM | NO_CONFIG | frozen | (d.stored_attr("length") & NO_WRITE);
                    Some((Slot::Data(V::Num(items.len() as f64)), bits))
                } else {
                    let stored = if d.attrs.is_some() {
                        d.stored_attr(key) & !GONE
                    } else {
                        0
                    };
                    index(key)
                        .and_then(|i| items.get(i))
                        .map(|v| (Slot::Data(v.clone()), frozen | stored))
                }
            }
            Kind::Prim(V::Str(s)) => {
                if key == "length" {
                    Some((Slot::Data(V::Num(s.encode_utf16().count() as f64)), FIXED))
                } else {
                    index(key).and_then(|i| {
                        let units: Vec<u16> = s.encode_utf16().collect();
                        units
                            .get(i)
                            .map(|u| (Slot::Data(V::from_units(&[*u])), NO_WRITE | NO_CONFIG))
                    })
                }
            }
            Kind::Func(c) if !gone => match key {
                "length" => {
                    let n = c
                        .func
                        .params()
                        .iter()
                        .take_while(|p| p.def.is_none() && !p.rest)
                        .count();
                    Some((Slot::Data(V::Num(n as f64)), META | frozen))
                }
                "name" => Some((
                    Slot::Data(V::Str(c.func.name.clone().unwrap_or_else(|| Str::from("")))),
                    META | frozen,
                )),
                _ => None,
            },
            Kind::Class(c) => match key {
                "length" if !gone => {
                    let n = c.cls.ctor.as_ref().map_or(0, |f| {
                        f.params().iter().take_while(|p| p.def.is_none() && !p.rest).count()
                    });
                    Some((Slot::Data(V::Num(n as f64)), META | frozen))
                }
                "name" if !gone => Some((Slot::Data(V::Str(c.name.clone())), META | frozen)),
                "prototype" => Some((Slot::Data(V::Obj(c.prototype.clone())), FIXED)),
                _ => None,
            },
            Kind::Regex(rx) if key == "lastIndex" => Some((Slot::Data(rx.last.value()), NO_ENUM | NO_CONFIG | frozen)),
            Kind::Native(n, Some(_)) if !gone && matches!(key, "length" | "name") => {
                let n = *n;
                native_length(n).map(|len| {
                    let v = if key == "length" {
                        V::Num(len as f64)
                    } else {
                        V::str(short_name(n))
                    };
                    (Slot::Data(v), META)
                })
            }
            _ => None,
        })
    }

    /// Every own key of `o`, enumerable or not, in the language's order: integer keys ascending, then the others
    /// as they were made, symbols (`@@…`) included.
    pub(crate) fn own_property_keys(&self, o: &O) -> R<Vec<Str>> {
        if matches!(o.0.borrow().kind, Kind::Proxy(..)) {
            return self.own_keys(o);
        }
        let mut keys = o.all_keys();
        let d = o.0.borrow();
        let has = |k: &str| d.props.contains_key(k);
        let gone = |k: &str| d.attrs.is_some() && d.stored_attr(k) & GONE != 0;
        let mut front: Vec<Str> = Vec::new();
        match &d.kind {
            Kind::Array(items) => {
                // The items come first in `all_keys`; `length` follows them.
                let at = items.len().min(keys.len());
                keys.insert(at, Str::from("length"));
            }
            Kind::Prim(V::Str(s)) => {
                let n = s.encode_utf16().count();
                let mut ints: Vec<Str> = (0..n).map(|i| Str::from(i.to_string())).collect();
                ints.push(Str::from("length"));
                ints.extend(keys);
                keys = ints;
            }
            Kind::Func(_) | Kind::Bound(..) => {
                for k in ["length", "name"] {
                    if !has(k) && !gone(k) {
                        front.push(Str::from(k));
                    }
                }
            }
            Kind::Class(_) => {
                for k in ["length", "name", "prototype"] {
                    let deleted = k != "prototype" && gone(k);
                    if !has(k) && !deleted {
                        front.push(Str::from(k));
                    }
                }
            }
            Kind::Regex(..) => front.push(Str::from("lastIndex")),
            _ => {}
        }
        if front.is_empty() {
            // Symbols last.
            let (syms, mut rest): (Vec<_>, Vec<_>) = keys.into_iter().partition(|k| k.starts_with("@@"));
            rest.extend(syms);
            return Ok(rest);
        }
        front.extend(keys);
        let (syms, mut rest): (Vec<_>, Vec<_>) = front.into_iter().partition(|k| k.starts_with("@@"));
        rest.extend(syms);
        Ok(rest)
    }

    /// An object for a descriptor.
    pub(crate) fn descriptor_object(&self, slot: Slot, bits: u8) -> V {
        let d = O::new(Kind::Plain, None);
        match slot {
            Slot::Data(v) => {
                d.set_own("value", v);
                d.set_own("writable", V::Bool(bits & NO_WRITE == 0));
            }
            Slot::Accessor(g, s) => {
                d.set_own("get", g.unwrap_or(V::Undef));
                d.set_own("set", s.unwrap_or(V::Undef));
            }
        }
        d.set_own("enumerable", V::Bool(bits & NO_ENUM == 0));
        d.set_own("configurable", V::Bool(bits & NO_CONFIG == 0));
        V::Obj(d)
    }

    /// `ToPropertyDescriptor`: the fields a descriptor object has, read as the language reads them.
    pub(crate) fn to_descriptor(&self, v: &V) -> R<Desc> {
        if !is_object(v) {
            return self.type_error(format!("Property description must be an object: {}", self.describe(v)));
        }
        let field = |k: &str| -> R<Option<V>> {
            Ok(if self.has_prop(v, k)? {
                Some(self.get_str(v, k)?)
            } else {
                None
            })
        };
        let mut d = Desc {
            enumerable: field("enumerable")?.map(|x| x.truthy()),
            configurable: field("configurable")?.map(|x| x.truthy()),
            value: field("value")?,
            writable: field("writable")?.map(|x| x.truthy()),
            ..Desc::default()
        };
        for (k, slot) in [("get", &mut d.get), ("set", &mut d.set)] {
            if let Some(f) = field(k)? {
                if !matches!(f, V::Undef) && !f.obj().is_some_and(|o| o.is_callable()) {
                    return self.type_error(format!("{k}ter must be a function: {}", self.describe(&f)));
                }
                *slot = Some(f);
            }
        }
        if d.is_accessor() && d.is_data() {
            return self.type_error(
                "Invalid property descriptor. Cannot both specify accessors and a value or writable attribute",
            );
        }
        Ok(d)
    }

    /// A descriptor written as a plain object of data fields (`{ value, writable, enumerable, configurable }`, as
    /// compiled class fields define them), read without the general lookup; `None` for any other.
    fn literal_descriptor(&self, v: &V) -> Option<Desc> {
        if self.patched() {
            return None;
        }
        let V::Obj(o) = v else { return None };
        let d = o.0.borrow();
        if !matches!(d.kind, Kind::Plain) || d.proto.is_some() || d.bare() || d.attrs.is_some() {
            return None;
        }
        let mut desc = Desc::default();
        for (k, slot) in d.props.iter() {
            let Slot::Data(x) = slot else { return None };
            match &**k {
                "value" => desc.value = Some(x.clone()),
                "writable" => desc.writable = Some(x.truthy()),
                "enumerable" => desc.enumerable = Some(x.truthy()),
                "configurable" => desc.configurable = Some(x.truthy()),
                "get" | "set" => return None,
                _ => {}
            }
        }
        Some(desc)
    }

    /// `[[DefineOwnProperty]]`: `false` when the object refuses the change.
    pub(crate) fn define_own(&self, o: &O, key: &str, desc: &Desc) -> R<bool> {
        // An ordinary property on a plain object, as an assignment would make it.
        if let (Some(v), Some(true), Some(true), Some(true)) =
            (&desc.value, desc.writable, desc.enumerable, desc.configurable)
        {
            let mut d = o.0.borrow_mut();
            if matches!(d.kind, Kind::Plain) && !d.frozen() && d.attrs.is_none() {
                if let Some(slot @ Slot::Data(_)) = d.props.get_mut(key) {
                    *slot = Slot::Data(v.clone());
                    return Ok(true);
                }
                if !d.closed() && !d.props.contains_key(key) {
                    d.props.push_new(super::props::intern(key), Slot::Data(v.clone()));
                    return Ok(true);
                }
            }
        }
        if let Some((t, h)) = self.proxy_parts(&V::Obj(o.clone())) {
            let trap = self.get_str(&h, "defineProperty")?;
            if trap.is_nullish() {
                return match t {
                    V::Obj(t) => self.define_own(&t, key, desc),
                    _ => Ok(false),
                };
            }
            let d = self.desc_value(desc);
            return Ok(self.call(&trap, h, vec![t, self.key_value(key), d])?.truthy());
        }
        if matches!(o.0.borrow().kind, Kind::Bytes(_)) {
            if let Some(done) = self.typed_define(o, key, desc)? {
                return Ok(done);
            }
        }
        self.touch(&o.0.borrow().kind);
        let array_len = match &o.0.borrow().kind {
            Kind::Array(items) => Some(items.len()),
            _ => None,
        };
        if let Some(len) = array_len {
            if key == "length" {
                return self.define_array_length(o, desc, len);
            }
            if let Some(i) = index(key) {
                if desc.is_accessor() && i >= len {
                    // A new item that is a getter or a setter: `undefined` among the items, the accessor beside them.
                    let mut d = o.0.borrow_mut();
                    if d.closed() || d.frozen() || d.stored_attr("length") & NO_WRITE != 0 {
                        return Ok(false);
                    }
                    if i > len + (1 << 20) {
                        drop(d);
                        return self.unsupported("writing far past the end of an array (a sparse array)");
                    }
                    self.charge((i + 1 - len) * 16)?;
                    let mut bits = super::value::ITEM_ACCESSOR;
                    if desc.enumerable != Some(true) {
                        bits |= NO_ENUM;
                    }
                    if desc.configurable != Some(true) {
                        bits |= NO_CONFIG;
                    }
                    if let Kind::Array(items) = &mut d.kind {
                        items.resize(i + 1, V::Undef);
                    }
                    d.props.insert(
                        super::props::intern(key),
                        Slot::Accessor(func(&desc.get), func(&desc.set)),
                    );
                    d.set_attr(key, bits);
                    return Ok(true);
                }
                if i >= len {
                    let mut d = o.0.borrow_mut();
                    if d.closed() || d.frozen() || d.stored_attr("length") & NO_WRITE != 0 {
                        return Ok(false);
                    }
                    if i > len + (1 << 20) {
                        drop(d);
                        return self.unsupported("writing far past the end of an array (a sparse array)");
                    }
                    self.charge((i + 1 - len) * 16)?;
                    // A new item takes the attributes the descriptor leaves out as `false`.
                    let mut bits = 0;
                    if desc.enumerable != Some(true) {
                        bits |= NO_ENUM;
                    }
                    if desc.configurable != Some(true) {
                        bits |= NO_CONFIG;
                    }
                    if desc.writable != Some(true) {
                        bits |= NO_WRITE;
                    }
                    if let Kind::Array(items) = &mut d.kind {
                        items.resize(i + 1, V::Undef);
                        items[i] = desc.value.clone().unwrap_or(V::Undef);
                    }
                    d.set_attr(key, bits);
                    return Ok(true);
                }
                // An item there already: described and changed as any property is, below.
            }
        }
        let current = self.own_property(o, key)?;
        // A string's own characters and `length` are not stored: they can only be described as they are.
        if matches!(o.0.borrow().kind, Kind::Prim(V::Str(_))) && !o.0.borrow().props.contains_key(key) {
            if let Some((Slot::Data(v), _)) = &current {
                let same = !desc.is_accessor()
                    && desc.writable != Some(true)
                    && desc.configurable != Some(true)
                    && desc.value.as_ref().is_none_or(|n| same_value(n, v));
                return Ok(same);
            }
        }
        let mut d = o.0.borrow_mut();
        let Some((cur, bits)) = current else {
            if d.closed() || d.frozen() {
                return Ok(false);
            }
            let slot = if desc.is_accessor() {
                Slot::Accessor(func(&desc.get), func(&desc.set))
            } else {
                Slot::Data(desc.value.clone().unwrap_or(V::Undef))
            };
            let mut bits = 0;
            if desc.enumerable != Some(true) {
                bits |= NO_ENUM;
            }
            if desc.configurable != Some(true) {
                bits |= NO_CONFIG;
            }
            if !desc.is_accessor() && desc.writable != Some(true) {
                bits |= NO_WRITE;
            }
            d.props.insert(super::props::intern(key), slot);
            d.set_attr(key, bits);
            return Ok(true);
        };
        let cur_acc = matches!(cur, Slot::Accessor(..));
        if bits & NO_CONFIG != 0 {
            if desc.configurable == Some(true) {
                return Ok(false);
            }
            if desc.enumerable.is_some_and(|e| e != (bits & NO_ENUM == 0)) {
                return Ok(false);
            }
            if desc.is_accessor() || desc.is_data() {
                if desc.is_accessor() != cur_acc {
                    return Ok(false);
                }
                match &cur {
                    Slot::Accessor(g, s) => {
                        let same = |new: &Option<V>, old: &Option<V>| {
                            new.as_ref()
                                .is_none_or(|n| same_value(n, old.as_ref().unwrap_or(&V::Undef)))
                        };
                        if !same(&desc.get, g) || !same(&desc.set, s) {
                            return Ok(false);
                        }
                    }
                    Slot::Data(v) => {
                        if bits & NO_WRITE != 0 {
                            if desc.writable == Some(true) {
                                return Ok(false);
                            }
                            if desc.value.as_ref().is_some_and(|n| !same_value(n, v)) {
                                return Ok(false);
                            }
                        }
                    }
                }
            }
        }
        if d.frozen() {
            // Nothing can change, and the checks above found that nothing does.
            return Ok(true);
        }
        let mut bits = bits & (NO_ENUM | NO_WRITE | NO_CONFIG);
        let slot = if desc.is_accessor() {
            let (g, s) = match &cur {
                Slot::Accessor(g, s) => (g.clone(), s.clone()),
                Slot::Data(_) => {
                    bits &= !NO_WRITE;
                    (None, None)
                }
            };
            let g = if desc.get.is_some() { func(&desc.get) } else { g };
            let s = if desc.set.is_some() { func(&desc.set) } else { s };
            Slot::Accessor(g, s)
        } else if desc.is_data() || !cur_acc {
            if cur_acc {
                bits |= NO_WRITE;
            }
            let v = match (&desc.value, &cur) {
                (Some(v), _) => v.clone(),
                (None, Slot::Data(v)) => v.clone(),
                (None, Slot::Accessor(..)) => V::Undef,
            };
            if let Some(w) = desc.writable {
                bits = if w { bits & !NO_WRITE } else { bits | NO_WRITE };
            }
            Slot::Data(v)
        } else {
            cur
        };
        if let Some(e) = desc.enumerable {
            bits = if e { bits & !NO_ENUM } else { bits | NO_ENUM };
        }
        if let Some(c) = desc.configurable {
            bits = if c { bits & !NO_CONFIG } else { bits | NO_CONFIG };
        }
        if matches!(slot, Slot::Accessor(..)) {
            bits &= !NO_WRITE;
        }
        // An array's item lives among its items; its attributes are kept by its key.
        if let (Kind::Array(items), Some(i), Slot::Data(v)) = (&mut d.kind, index(key), &slot) {
            if let Some(item) = items.get_mut(i) {
                *item = v.clone();
                // An accessor item that becomes a data one leaves the properties for the items.
                if d.attrs.is_some() && d.stored_attr(key) & super::value::ITEM_ACCESSOR != 0 {
                    d.props.shift_remove(key);
                }
                d.set_attr(key, bits);
                return Ok(true);
            }
        }
        if let (Kind::Array(items), Some(i), Slot::Accessor(..)) = (&mut d.kind, index(key), &slot) {
            if let Some(item) = items.get_mut(i) {
                *item = V::Undef;
                d.props.insert(super::props::intern(key), slot);
                d.set_attr(key, bits | super::value::ITEM_ACCESSOR);
                return Ok(true);
            }
        }
        d.props.insert(super::props::intern(key), slot);
        d.set_attr(key, bits);
        Ok(true)
    }

    fn define_array_length(&self, o: &O, desc: &Desc, len: usize) -> R<bool> {
        if desc.is_accessor() || desc.configurable == Some(true) || desc.enumerable == Some(true) {
            return Ok(false);
        }
        let fixed = {
            let d = o.0.borrow();
            d.frozen() || d.stored_attr("length") & NO_WRITE != 0
        };
        if let Some(v) = &desc.value {
            let n = self.to_num(v)?;
            if n < 0.0 || n.fract() != 0.0 || n > super::builtins::MAX_ARRAY as f64 || n.is_nan() {
                return Err(Ctl::Throw(self.error("RangeError", "Invalid array length")));
            }
            if fixed {
                return Ok(n as usize == len && desc.writable != Some(true));
            }
            self.set(&V::Obj(o.clone()), "length", V::Num(n))?;
        } else if fixed && desc.writable == Some(true) {
            return Ok(false);
        }
        if desc.writable == Some(false) {
            o.0.borrow_mut().set_attr("length", NO_WRITE);
        }
        Ok(true)
    }

    /// A descriptor as an object, with only the fields it has.
    fn desc_value(&self, desc: &Desc) -> V {
        let d = O::new(Kind::Plain, None);
        if let Some(v) = &desc.value {
            d.set_own("value", v.clone());
        }
        if let Some(w) = desc.writable {
            d.set_own("writable", V::Bool(w));
        }
        if let Some(g) = &desc.get {
            d.set_own("get", g.clone());
        }
        if let Some(s) = &desc.set {
            d.set_own("set", s.clone());
        }
        if let Some(e) = desc.enumerable {
            d.set_own("enumerable", V::Bool(e));
        }
        if let Some(c) = desc.configurable {
            d.set_own("configurable", V::Bool(c));
        }
        V::Obj(d)
    }

    /// A key as a value: a symbol's key (`@@…`) as the symbol. A well-known symbol is the one `Symbol` holds; any
    /// other is made again from its key, which makes it the same symbol (see `bigint::same`).
    pub(crate) fn key_value(&self, key: &str) -> V {
        let Some(sym) = key.strip_prefix("@@") else {
            return V::str(key);
        };
        if let Some(name) = sym.strip_prefix("Symbol.") {
            if let Ok(V::Obj(s)) = self.get_str(&self.native("Symbol"), name) {
                if matches!(s.0.borrow().kind, Kind::Symbol(_)) {
                    return V::Obj(s);
                }
            }
        }
        V::Obj(O::new(Kind::Symbol(Str::from(sym)), None))
    }

    /// `delete o[key]`: `false` when the property cannot be deleted.
    pub(crate) fn delete_prop(&self, o: &O, key: &str) -> R<bool> {
        if let Some((t, h)) = self.proxy_parts(&V::Obj(o.clone())) {
            let trap = self.get_str(&h, "deleteProperty")?;
            if trap.is_nullish() {
                return match t {
                    V::Obj(t) => self.delete_prop(&t, key),
                    _ => Ok(true),
                };
            }
            return Ok(self.call(&trap, h, vec![t, self.key_value(key)])?.truthy());
        }
        let mut d = o.0.borrow_mut();
        if matches!(d.kind, Kind::Bytes(_)) {
            drop(d);
            if let Some(found) = self.typed_has(o, key) {
                return Ok(!found);
            }
            d = o.0.borrow_mut();
        }
        self.touch(&d.kind);
        let frozen = d.frozen();
        if d.props.contains_key(key) {
            if frozen || d.stored_attr(key) & NO_CONFIG != 0 {
                return Ok(false);
            }
            d.props.shift_remove(key);
            // An accessor item: the array is dense, so the last item goes, any other is left `undefined`.
            if let (Kind::Array(items), Some(i)) = (&mut d.kind, index(key)) {
                if i + 1 == items.len() {
                    items.pop();
                }
            }
            // A built-in's member, once deleted, stays deleted.
            let keep = if matches!(d.kind, Kind::Native(..) | Kind::Builtin(_)) {
                GONE
            } else {
                0
            };
            d.set_attr(key, keep);
            return Ok(true);
        }
        let virtual_meta = matches!(
            d.kind,
            Kind::Func(_) | Kind::Class(_) | Kind::Native(..) | Kind::Bound(..)
        ) && matches!(key, "length" | "name");
        if virtual_meta {
            if frozen {
                return Ok(false);
            }
            d.set_attr(key, GONE);
            return Ok(true);
        }
        match &mut d.kind {
            Kind::Array(items) => {
                if key == "length" {
                    return Ok(false);
                }
                if let Some(i) = index(key) {
                    if i < items.len() {
                        if frozen {
                            return Ok(false);
                        }
                        if d.attrs.is_some() && d.stored_attr(key) & NO_CONFIG != 0 {
                            return Ok(false);
                        }
                        if d.attrs.is_some() && d.stored_attr(key) & super::value::ITEM_ACCESSOR != 0 {
                            d.props.shift_remove(key);
                        }
                        d.set_attr(key, 0);
                        let Kind::Array(items) = &mut d.kind else {
                            unreachable!()
                        };
                        // Arrays are dense: the last item goes, any other is left `undefined`.
                        if i + 1 == items.len() {
                            items.pop();
                        } else {
                            items[i] = V::Undef;
                        }
                    }
                }
                Ok(true)
            }
            Kind::Prim(V::Str(s)) => Ok(!(key == "length" || index(key).is_some_and(|i| i < s.encode_utf16().count()))),
            Kind::Class(_) if key == "prototype" => Ok(false),
            Kind::Regex(..) if key == "lastIndex" => Ok(false),
            _ => Ok(true),
        }
    }

    /// `delete target[key]` as the language runs it: a property that cannot be deleted throws.
    pub(crate) fn delete_value(&self, target: &V, key: &str) -> R<V> {
        match target {
            V::Obj(o) => {
                if self.delete_prop(o, key)? {
                    Ok(V::Bool(true))
                } else {
                    self.type_error(format!("Cannot delete property '{key}' of {}", self.describe(target)))
                }
            }
            V::Undef | V::Null => {
                self.type_error(format!("Cannot convert undefined or null to object (deleting '{key}')"))
            }
            _ => Ok(V::Bool(true)),
        }
    }

    /// `ToObject`: a primitive in its wrapper.
    pub(crate) fn to_object(&self, v: &V) -> R<O> {
        match v {
            v @ V::Obj(_) if super::bigint::is_bigint(v) => Ok(O::new(
                Kind::Prim(v.clone()),
                self.native("BigInt.prototype").obj().cloned(),
            )),
            v @ V::Obj(_) if super::value::wtf_of(v).is_some() => Ok(O::new(
                Kind::Prim(v.clone()),
                self.native("String.prototype").obj().cloned(),
            )),
            V::Obj(o) => Ok(o.clone()),
            V::Undef | V::Null => self.type_error("Cannot convert undefined or null to object"),
            p => Ok(O::new(Kind::Prim(p.clone()), None)),
        }
    }

    /// `Object.prototype.toString`.
    fn object_to_string(&self, this: &V) -> R<V> {
        let o = match this {
            V::Undef => return Ok(V::str("[object Undefined]")),
            V::Null => return Ok(V::str("[object Null]")),
            v => self.to_object(v)?,
        };
        let builtin = match &o.0.borrow().kind {
            Kind::Array(_) | Kind::Builtin("Array.prototype") => "Array",
            Kind::Func(_)
            | Kind::Native(..)
            | Kind::Class(_)
            | Kind::Bound(..)
            | Kind::Builtin("Function.prototype") => "Function",
            Kind::Date(_) => "Date",
            Kind::Regex(..) => "RegExp",
            Kind::Error => "Error",
            Kind::Prim(V::Str(_)) => "String",
            Kind::Prim(V::Num(_)) => "Number",
            Kind::Prim(V::Bool(_)) => "Boolean",
            _ => "Object",
        };
        let tag = self.get_str(&V::Obj(o), "@@Symbol.toStringTag")?;
        Ok(V::Str(Str::from(match tag {
            V::Str(t) => format!("[object {t}]"),
            _ => format!("[object {builtin}]"),
        })))
    }

    /// The members of `Object`, `Reflect` and `Object.prototype` that inspect and change objects; `None` for any
    /// other name.
    pub(crate) fn object_native(&self, name: &str, this: &V, args: &[V]) -> R<Option<V>> {
        let a = |i: usize| args.get(i).cloned().unwrap_or(V::Undef);
        let target = |what: &str| -> R<O> {
            match a(0) {
                V::Obj(o) if is_object(&a(0)) => Ok(o),
                v => self.type_error(format!("{what} called on non-object {}", self.describe(&v))),
            }
        };
        Ok(Some(match name {
            "Object" => match a(0) {
                V::Undef | V::Null => V::Obj(O::new(Kind::Plain, None)),
                v => V::Obj(self.to_object(&v)?),
            },
            "o.hasOwnProperty" => {
                let k = self.key(&a(0))?;
                let o = self.to_object(this)?;
                if let Some(d) = self.proxy_own_descriptor(&V::Obj(o.clone()), &k)? {
                    return Ok(Some(V::Bool(!d.is_nullish())));
                }
                V::Bool(self.own_property(&o, &k)?.is_some())
            }
            "Object.hasOwn" => {
                let o = self.to_object(&a(0))?;
                let k = self.key(&a(1))?;
                if let Some(d) = self.proxy_own_descriptor(&V::Obj(o.clone()), &k)? {
                    return Ok(Some(V::Bool(!d.is_nullish())));
                }
                V::Bool(self.own_property(&o, &k)?.is_some())
            }
            "o.propertyIsEnumerable" => {
                let k = self.key(&a(0))?;
                let o = self.to_object(this)?;
                V::Bool(self.own_property(&o, &k)?.is_some_and(|(_, b)| b & NO_ENUM == 0))
            }
            "o.isPrototypeOf" => {
                let v = match a(0) {
                    V::Obj(v) if is_object(&a(0)) => v,
                    _ => return Ok(Some(V::Bool(false))),
                };
                let t = self.to_object(this)?;
                let mut cur = self.proto_of(&v);
                let mut found = false;
                while let Some(c) = cur {
                    if c.ptr_eq(&t) {
                        found = true;
                        break;
                    }
                    cur = self.proto_of(&c);
                }
                V::Bool(found)
            }
            "o.toString" => self.object_to_string(this)?,
            "species" => this.clone(),
            n if n.starts_with("re.get.") => {
                let flag = |c: char| -> &'static str {
                    match c {
                        'g' => "global",
                        'i' => "ignoreCase",
                        'm' => "multiline",
                        'y' => "sticky",
                        'u' => "unicode",
                        's' => "dotAll",
                        'd' => "hasIndices",
                        _ => "unicodeSets",
                    }
                };
                let key = &n[7..];
                let regex = match this {
                    V::Obj(o) => match &o.0.borrow().kind {
                        Kind::Regex(rx) => Some((rx.src.clone(), rx.flags.clone())),
                        Kind::Builtin("RegExp.prototype") => None,
                        _ => {
                            return self.type_error(format!(
                                "RegExp.prototype.{key} getter called on a value that is not a RegExp"
                            ))
                        }
                    },
                    _ => {
                        return self.type_error(format!(
                            "RegExp.prototype.{key} getter called on a value that is not an object"
                        ))
                    }
                };
                match (regex, key) {
                    (Some((src, _)), "source") => V::Str(Str::from(super::regexp::escape_source(&src))),
                    (None, "source") => V::str("(?:)"),
                    (_, "flags") => {
                        // Read through the flag accessors, in the order the language lists them.
                        let mut out = String::new();
                        for c in ['d', 'g', 'i', 'm', 's', 'u', 'v', 'y'] {
                            if self.get_str(this, flag(c))?.truthy() {
                                out.push(c);
                            }
                        }
                        V::Str(Str::from(out))
                    }
                    (Some((_, flags)), k) => V::Bool(flags.chars().any(|c| flag(c) == k)),
                    (None, _) => V::Undef,
                }
            }
            "o.valueOf" => V::Obj(self.to_object(this)?),
            "Object.getOwnPropertyNames" => {
                let o = self.to_object(&a(0))?;
                let keys = self.own_property_keys(&o)?;
                self.array(keys.into_iter().filter(|k| !k.starts_with("@@")).map(V::Str).collect())
            }
            "Object.getOwnPropertySymbols" => {
                let o = self.to_object(&a(0))?;
                let keys = self.own_property_keys(&o)?;
                self.array(
                    keys.iter()
                        .filter(|k| k.starts_with("@@"))
                        .map(|k| self.key_value(k))
                        .collect(),
                )
            }
            "Reflect.ownKeys" => {
                let o = target("Reflect.ownKeys")?;
                let keys = self.own_property_keys(&o)?;
                self.array(keys.iter().map(|k| self.key_value(k)).collect())
            }
            "Object.getOwnPropertyDescriptor" | "Reflect.getOwnPropertyDescriptor" => {
                let o = if name == "Reflect.getOwnPropertyDescriptor" {
                    target(name)?
                } else {
                    self.to_object(&a(0))?
                };
                let k = self.key(&a(1))?;
                if let Some(d) = self.proxy_own_descriptor(&V::Obj(o.clone()), &k)? {
                    return Ok(Some(d));
                }
                match self.own_property(&o, &k)? {
                    Some((slot, bits)) => self.descriptor_object(slot, bits),
                    None => V::Undef,
                }
            }
            "Object.getOwnPropertyDescriptors" => {
                let o = self.to_object(&a(0))?;
                let ov = V::Obj(o.clone());
                let out = O::new(Kind::Plain, None);
                for k in self.own_property_keys(&o)? {
                    if let Some(d) = self.proxy_own_descriptor(&ov, &k)? {
                        if !matches!(d, V::Undef) {
                            out.set_own(&k, d);
                        }
                    } else if let Some((slot, bits)) = self.own_property(&o, &k)? {
                        out.set_own(&k, self.descriptor_object(slot, bits));
                    }
                }
                V::Obj(out)
            }
            "Object.defineProperty" => {
                let o = target("Object.defineProperty")?;
                let k = self.key(&a(1))?;
                let desc = match self.literal_descriptor(&a(2)) {
                    Some(d) => d,
                    None => self.to_descriptor(&a(2))?,
                };
                if !self.define_own(&o, &k, &desc)? {
                    return self.type_error(format!("Cannot redefine property: {k}"));
                }
                a(0)
            }
            "Reflect.defineProperty" => {
                let o = target(name)?;
                let k = self.key(&a(1))?;
                let desc = self.to_descriptor(&a(2))?;
                V::Bool(self.define_own(&o, &k, &desc)?)
            }
            "Object.defineProperties" => {
                let o = target("Object.defineProperties")?;
                self.define_properties(&o, &a(1))?;
                a(0)
            }
            "Object.create" => {
                let o = match a(0) {
                    V::Obj(p) if is_object(&a(0)) => O::new(Kind::Plain, Some(p)),
                    V::Null => {
                        let o = O::new(Kind::Plain, None);
                        o.0.borrow_mut().set_bare(true);
                        o
                    }
                    v => {
                        return self.type_error(format!(
                            "Object prototype may only be an Object or null: {}",
                            self.describe(&v)
                        ))
                    }
                };
                if !matches!(a(1), V::Undef) {
                    self.define_properties(&o, &a(1))?;
                }
                V::Obj(o)
            }
            "Object.getPrototypeOf" | "Reflect.getPrototypeOf" => {
                let o = if name == "Reflect.getPrototypeOf" {
                    target(name)?
                } else {
                    self.to_object(&a(0))?
                };
                self.prototype_of(&o)?.map_or(V::Null, V::Obj)
            }
            "Object.setPrototypeOf" | "Reflect.setPrototypeOf" => {
                let reflect = name == "Reflect.setPrototypeOf";
                let o = match a(0) {
                    V::Obj(o) if is_object(&a(0)) => o,
                    V::Undef | V::Null => return self.type_error("Object.setPrototypeOf called on null or undefined"),
                    v if !reflect => return Ok(Some(v)),
                    v => return self.type_error(format!("{name} called on non-object {}", self.describe(&v))),
                };
                let p = match a(1) {
                    V::Obj(p) if is_object(&a(1)) => Some(p),
                    V::Null => None,
                    v => {
                        return self.type_error(format!(
                            "Object prototype may only be an Object or null: {}",
                            self.describe(&v)
                        ))
                    }
                };
                let ok = self.set_prototype(&o, p)?;
                if reflect {
                    V::Bool(ok)
                } else if ok {
                    a(0)
                } else {
                    return self.type_error("Cannot set the prototype of this object");
                }
            }
            "Object.preventExtensions" | "Reflect.preventExtensions" => match a(0) {
                V::Obj(o) if is_object(&a(0)) => {
                    let ok = self.prevent_extensions(&o)?;
                    if name == "Reflect.preventExtensions" {
                        V::Bool(ok)
                    } else if ok {
                        a(0)
                    } else {
                        return self.type_error("Cannot prevent extensions of this object");
                    }
                }
                v if name == "Reflect.preventExtensions" => {
                    return self.type_error(format!("{name} called on non-object {}", self.describe(&v)))
                }
                v => v,
            },
            "Object.isExtensible" | "Reflect.isExtensible" => match a(0) {
                V::Obj(o) if is_object(&a(0)) => V::Bool(self.is_extensible(&o)?),
                v if name == "Reflect.isExtensible" => {
                    return self.type_error(format!("{name} called on non-object {}", self.describe(&v)))
                }
                _ => V::Bool(false),
            },
            "Object.freeze" => {
                if let V::Obj(o) = &a(0) {
                    self.touch(&o.0.borrow().kind);
                    let d = o.0.borrow_mut();
                    d.set_frozen(true);
                    d.set_closed(true);
                }
                a(0)
            }
            "Object.seal" => {
                if let V::Obj(o) = &a(0) {
                    let keys = self.own_property_keys(o)?;
                    let mut d = o.0.borrow_mut();
                    for k in keys {
                        if d.props.contains_key(&k) {
                            let b = d.stored_attr(&k);
                            d.set_attr(&k, b | NO_CONFIG);
                        }
                    }
                    d.set_closed(true);
                }
                a(0)
            }
            "Object.isFrozen" | "Object.isSealed" => match a(0) {
                V::Obj(o) => {
                    if o.0.borrow().frozen() {
                        return Ok(Some(V::Bool(true)));
                    }
                    if !o.0.borrow().closed() {
                        return Ok(Some(V::Bool(false)));
                    }
                    let mut all = true;
                    for k in self.own_property_keys(&o)? {
                        if let Some((slot, bits)) = self.own_property(&o, &k)? {
                            let writable = matches!(slot, Slot::Data(_)) && bits & NO_WRITE == 0;
                            if bits & NO_CONFIG == 0 || (name == "Object.isFrozen" && writable) {
                                all = false;
                                break;
                            }
                        }
                    }
                    V::Bool(all)
                }
                _ => V::Bool(true),
            },
            "Reflect.get" => {
                let o = target(name)?;
                let k = self.key(&a(1))?;
                let receiver = if args.len() > 2 { a(2) } else { V::Obj(o.clone()) };
                self.get_from(&V::Obj(o), &k, &receiver)?
            }
            "Reflect.set" => {
                let o = target(name)?;
                let k = self.key(&a(1))?;
                match self.set(&V::Obj(o), &k, a(2)) {
                    Ok(()) => V::Bool(true),
                    Err(Ctl::Throw(e)) if self.is_type_error(&e) => V::Bool(false),
                    Err(e) => return Err(e),
                }
            }
            "Reflect.has" => {
                target(name)?;
                V::Bool(self.has_prop(&a(0), &self.key(&a(1))?)?)
            }
            "Reflect.deleteProperty" => {
                let o = target(name)?;
                V::Bool(self.delete_prop(&o, &self.key(&a(1))?)?)
            }
            "Reflect.apply" => {
                if a(0).type_of() != "function" {
                    return self.type_error("Reflect.apply target is not a function");
                }
                if !matches!(a(2), V::Obj(_)) {
                    return self.type_error("CreateListFromArrayLike called on non-object");
                }
                let list = self.array_like(&a(2))?;
                return self.call(&a(0), a(1), list).map(Some);
            }
            "Reflect.construct" => {
                if !self.is_constructor(&a(0)) {
                    return self.type_error("Reflect.construct target is not a constructor");
                }
                if args.len() > 2 && !self.is_constructor(&a(2)) {
                    return self.type_error("Reflect.construct newTarget is not a constructor");
                }
                if !matches!(a(1), V::Obj(_)) {
                    return self.type_error("CreateListFromArrayLike called on non-object");
                }
                let list = self.array_like(&a(1))?;
                return self.construct(&a(0), list).map(Some);
            }
            _ => return Ok(None),
        }))
    }

    /// The elements of an array-like object, by its `length`.
    fn array_like(&self, v: &V) -> R<Vec<V>> {
        if let V::Obj(o) = v {
            if let Some(items) = o.0.borrow().plain_items() {
                return Ok(items.clone());
            }
        }
        let len = self.to_num(&self.get_str(v, "length")?)?;
        let len = if len.is_nan() || len < 0.0 { 0 } else { len as usize };
        if len > 1 << 20 {
            return self.unsupported("an argument list of more than a million items");
        }
        (0..len).map(|i| self.get_str(v, &i.to_string())).collect()
    }

    /// Whether `v` can be called with `new`.
    pub(crate) fn is_constructor(&self, v: &V) -> bool {
        let Some(o) = v.obj() else { return false };
        match &o.0.borrow().kind {
            Kind::Class(_) => true,
            Kind::Func(c) => !c.func.arrow && !c.func.is_async && !c.func.gen,
            Kind::Native(n, None) => {
                ERROR_TYPES.contains(n)
                    || matches!(
                        *n,
                        "Object"
                            | "Function"
                            | "Array"
                            | "String"
                            | "Number"
                            | "Boolean"
                            | "Date"
                            | "RegExp"
                            | "Map"
                            | "Set"
                            | "WeakMap"
                            | "WeakSet"
                            | "Promise"
                            | "Proxy"
                            | "URL"
                            | "URLSearchParams"
                            | "Intl.DisplayNames"
                            | "Intl.Locale"
                            | "Intl.NumberFormat"
                            | "ArrayBuffer"
                            | "DataView"
                            | "%TypedArray%"
                            | "TextEncoder"
                            | "TextDecoder"
                            | "WeakRef"
                            | "Intl.DateTimeFormat"
                            | "Intl.PluralRules"
                            | "Intl.RelativeTimeFormat"
                            | "Intl.ListFormat"
                            | "Intl.Segmenter"
                            | "Intl.Collator"
                    )
                    || super::typed::TYPED.contains(n)
            }
            Kind::Bound(b) => self.is_constructor(&b.0),
            Kind::Proxy(p) => self.is_constructor(&p.0),
            _ => false,
        }
    }

    /// `[[PreventExtensions]]`: a proxy answers through its trap.
    fn prevent_extensions(&self, o: &O) -> R<bool> {
        if let Some((t, h)) = self.proxy_parts(&V::Obj(o.clone())) {
            let trap = self.get_str(&h, "preventExtensions")?;
            if trap.is_nullish() {
                return match t {
                    V::Obj(t) => self.prevent_extensions(&t),
                    _ => Ok(false),
                };
            }
            return Ok(self.call(&trap, h, vec![t])?.truthy());
        }
        o.0.borrow_mut().set_closed(true);
        Ok(true)
    }

    /// `[[IsExtensible]]`: a proxy answers through its trap.
    fn is_extensible(&self, o: &O) -> R<bool> {
        if let Some((t, h)) = self.proxy_parts(&V::Obj(o.clone())) {
            let trap = self.get_str(&h, "isExtensible")?;
            if trap.is_nullish() {
                return match t {
                    V::Obj(t) => self.is_extensible(&t),
                    _ => Ok(false),
                };
            }
            return Ok(self.call(&trap, h, vec![t])?.truthy());
        }
        let d = o.0.borrow();
        Ok(!d.closed() && !d.frozen())
    }

    /// What `String(symbol)` gives: `Symbol(description)`.
    pub(crate) fn symbol_text(&self, o: &O) -> Str {
        match &o.0.borrow().kind {
            // Without the number that tells symbols of one description apart.
            Kind::Symbol(d) => Str::from(format!(
                "Symbol({})",
                d.rsplit_once('#')
                    .filter(|(_, n)| n.bytes().all(|b| b.is_ascii_digit()))
                    .map_or(&**d, |(x, _)| x)
            )),
            _ => Str::from(""),
        }
    }

    /// Whether a thrown value is a `TypeError`.
    fn is_type_error(&self, e: &V) -> bool {
        self.get_str(e, "name")
            .is_ok_and(|n| matches!(n, V::Str(s) if &*s == "TypeError"))
    }

    /// `Object.getPrototypeOf` for an object, a proxy answering through its trap.
    pub(crate) fn prototype_of(&self, o: &O) -> R<Option<O>> {
        if let Some((t, h)) = self.proxy_parts(&V::Obj(o.clone())) {
            let trap = self.get_str(&h, "getPrototypeOf")?;
            if trap.is_nullish() {
                return match t {
                    V::Obj(t) => self.prototype_of(&t),
                    _ => Ok(None),
                };
            }
            return Ok(match self.call(&trap, h, vec![t])? {
                V::Obj(p) => Some(p),
                _ => None,
            });
        }
        Ok(self.proto_of(o))
    }

    /// `Object.setPrototypeOf`: `false` when the object is not extensible or the change would make a cycle.
    fn set_prototype(&self, o: &O, p: Option<O>) -> R<bool> {
        let same = match (&self.proto_of(o), &p) {
            (Some(a), Some(b)) => a.ptr_eq(b),
            (None, None) => true,
            _ => false,
        };
        if same {
            return Ok(true);
        }
        {
            let d = o.0.borrow();
            if d.closed() || d.frozen() || matches!(d.kind, Kind::Builtin("Object.prototype")) {
                return Ok(false);
            }
        }
        let mut cur = p.clone();
        while let Some(c) = cur {
            if c.ptr_eq(o) {
                return Ok(false);
            }
            cur = self.proto_of(&c);
        }
        let mut d = o.0.borrow_mut();
        self.touch(&d.kind);
        d.set_bare(p.is_none());
        d.proto = p;
        Ok(true)
    }

    /// `Object.defineProperties(o, props)`: every descriptor is read before any is applied.
    fn define_properties(&self, o: &O, props: &V) -> R<()> {
        let src = self.to_object(props)?;
        let src_v = V::Obj(src.clone());
        let mut descs = Vec::new();
        for k in self.own_property_keys(&src)? {
            let enumerable = match self.proxy_own_descriptor(&src_v, &k)? {
                Some(d) => !d.is_nullish() && self.get_str(&d, "enumerable")?.truthy(),
                None => self.own_property(&src, &k)?.is_some_and(|(_, b)| b & NO_ENUM == 0),
            };
            if enumerable {
                let d = self.to_descriptor(&self.get_str(&src_v, &k)?)?;
                descs.push((k, d));
            }
        }
        for (k, d) in descs {
            if !self.define_own(o, &k, &d)? {
                return self.type_error(format!("Cannot redefine property: {k}"));
            }
        }
        Ok(())
    }
}

/// Keys a fast lookup by name cannot answer: what a prototype holds besides methods.
#[inline]
fn needs_prototype(key: &str) -> bool {
    key.as_bytes().first() == Some(&b'@') || key == "constructor"
}

/// An array index written as a key (`"3"`), when it is one.
fn index(key: &str) -> Option<usize> {
    if !key.as_bytes().first().is_some_and(u8::is_ascii_digit) || (key.len() > 1 && key.starts_with('0')) {
        return None;
    }
    key.parse().ok()
}

/// `RegExp.prototype`'s accessors, by key.
const REGEX_GETTERS: &[(&str, &str)] = &[
    ("dotAll", "re.get.dotAll"),
    ("flags", "re.get.flags"),
    ("global", "re.get.global"),
    ("hasIndices", "re.get.hasIndices"),
    ("ignoreCase", "re.get.ignoreCase"),
    ("multiline", "re.get.multiline"),
    ("source", "re.get.source"),
    ("sticky", "re.get.sticky"),
    ("unicode", "re.get.unicode"),
    ("unicodeSets", "re.get.unicodeSets"),
];

const MATH: &[&str] = &[
    "Math.abs",
    "Math.acos",
    "Math.acosh",
    "Math.asin",
    "Math.asinh",
    "Math.atan",
    "Math.atanh",
    "Math.atan2",
    "Math.cbrt",
    "Math.ceil",
    "Math.clz32",
    "Math.cos",
    "Math.cosh",
    "Math.exp",
    "Math.expm1",
    "Math.floor",
    "Math.fround",
    "Math.hypot",
    "Math.imul",
    "Math.log",
    "Math.log1p",
    "Math.log10",
    "Math.log2",
    "Math.max",
    "Math.min",
    "Math.pow",
    "Math.random",
    "Math.round",
    "Math.sign",
    "Math.sin",
    "Math.sinh",
    "Math.sqrt",
    "Math.tan",
    "Math.tanh",
    "Math.trunc",
];

const REFLECT: &[&str] = &[
    "Reflect.apply",
    "Reflect.construct",
    "Reflect.defineProperty",
    "Reflect.deleteProperty",
    "Reflect.get",
    "Reflect.getOwnPropertyDescriptor",
    "Reflect.getPrototypeOf",
    "Reflect.has",
    "Reflect.isExtensible",
    "Reflect.ownKeys",
    "Reflect.preventExtensions",
    "Reflect.set",
    "Reflect.setPrototypeOf",
];
