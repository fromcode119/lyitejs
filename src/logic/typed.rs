//! Binary data: `ArrayBuffer`, the typed arrays (`Uint8Array`, `Float64Array`, …), `DataView`, and the host's
//! `TextEncoder`, `TextDecoder`, `atob` and `btoa`.
//!
//! A buffer is a block of bytes held by reference ([`Store`]); a typed array or a data view is a window on a
//! buffer, and every view on one buffer sees the others' writes. Items are stored little-endian, as on every
//! platform a server runs on. A typed array's items are integer-indexed properties: a numeric key reads or writes
//! an item, or nothing when it is out of range, and never reaches the prototype chain.

use crate::logic::jstr::Str;
use std::cell::RefCell;
use std::rc::Rc;

use super::bigint::BigInt;
use super::interp::{Ctl, Interp, R};
use super::intrinsics::{put, FIXED, META, METHOD};
use super::value::{num_to_str, str_to_num, Kind, Slot, NO_ENUM, NO_WRITE, O, V};

/// The bytes of one buffer, shared by the buffer and every view on it.
pub type Store = Rc<RefCell<Vec<u8>>>;

/// The largest buffer a render may make.
const MAX_BYTES: usize = 1 << 30;

/// The element type of a typed array.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Ty {
    I8,
    U8,
    U8C,
    I16,
    U16,
    I32,
    U32,
    F32,
    F64,
    I64,
    U64,
}

/// The typed array constructors, in the order the language lists them.
pub const TYPED: [&str; 11] = [
    "Int8Array",
    "Uint8Array",
    "Uint8ClampedArray",
    "Int16Array",
    "Uint16Array",
    "Int32Array",
    "Uint32Array",
    "Float32Array",
    "Float64Array",
    "BigInt64Array",
    "BigUint64Array",
];

const ALL_TY: [Ty; 11] = [
    Ty::I8,
    Ty::U8,
    Ty::U8C,
    Ty::I16,
    Ty::U16,
    Ty::I32,
    Ty::U32,
    Ty::F32,
    Ty::F64,
    Ty::I64,
    Ty::U64,
];

impl Ty {
    pub fn size(self) -> usize {
        match self {
            Ty::I8 | Ty::U8 | Ty::U8C => 1,
            Ty::I16 | Ty::U16 => 2,
            Ty::I32 | Ty::U32 | Ty::F32 => 4,
            Ty::F64 | Ty::I64 | Ty::U64 => 8,
        }
    }
    pub fn name(self) -> &'static str {
        TYPED[ALL_TY.iter().position(|t| *t == self).unwrap_or(0)]
    }
    pub fn proto(self) -> &'static str {
        match self {
            Ty::I8 => "Int8Array.prototype",
            Ty::U8 => "Uint8Array.prototype",
            Ty::U8C => "Uint8ClampedArray.prototype",
            Ty::I16 => "Int16Array.prototype",
            Ty::U16 => "Uint16Array.prototype",
            Ty::I32 => "Int32Array.prototype",
            Ty::U32 => "Uint32Array.prototype",
            Ty::F32 => "Float32Array.prototype",
            Ty::F64 => "Float64Array.prototype",
            Ty::I64 => "BigInt64Array.prototype",
            Ty::U64 => "BigUint64Array.prototype",
        }
    }
    pub fn of(name: &str) -> Option<Ty> {
        TYPED.iter().position(|n| *n == name).map(|i| ALL_TY[i])
    }
    pub fn big(self) -> bool {
        matches!(self, Ty::I64 | Ty::U64)
    }

    /// The item at the start of `b`.
    fn read(self, b: &[u8]) -> V {
        let n = |k: usize| -> [u8; 8] {
            let mut a = [0u8; 8];
            a[..k].copy_from_slice(&b[..k]);
            a
        };
        match self {
            Ty::I8 => V::Num(b[0] as i8 as f64),
            Ty::U8 | Ty::U8C => V::Num(b[0] as f64),
            Ty::I16 => V::Num(i16::from_le_bytes([b[0], b[1]]) as f64),
            Ty::U16 => V::Num(u16::from_le_bytes([b[0], b[1]]) as f64),
            Ty::I32 => V::Num(i32::from_le_bytes([b[0], b[1], b[2], b[3]]) as f64),
            Ty::U32 => V::Num(u32::from_le_bytes([b[0], b[1], b[2], b[3]]) as f64),
            Ty::F32 => V::Num(f32::from_le_bytes([b[0], b[1], b[2], b[3]]) as f64),
            Ty::F64 => V::Num(f64::from_le_bytes(n(8))),
            Ty::I64 => super::bigint::value(BigInt::from_i64(i64::from_le_bytes(n(8)))),
            Ty::U64 => super::bigint::value(BigInt::from_u64(u64::from_le_bytes(n(8)))),
        }
    }

    /// Writes `e` at the start of `b`, converted as the language converts for this type.
    fn write(self, b: &mut [u8], e: &Elem) {
        match (self, e) {
            (Ty::I64 | Ty::U64, Elem::Big(x)) => b[..8].copy_from_slice(&x.wrapping_u64().to_le_bytes()),
            (Ty::F32, Elem::Num(x)) => b[..4].copy_from_slice(&(*x as f32).to_le_bytes()),
            (Ty::F64, Elem::Num(x)) => b[..8].copy_from_slice(&x.to_le_bytes()),
            (Ty::U8C, Elem::Num(x)) => b[0] = clamp(*x),
            (_, Elem::Num(x)) => {
                let bits = modulo(*x, self.size() as u32 * 8);
                b[..self.size()].copy_from_slice(&bits.to_le_bytes()[..self.size()]);
            }
            _ => {}
        }
    }
}

/// A value converted for storing: a number, or a BigInt for the 64-bit integer types.
pub enum Elem {
    Num(f64),
    Big(Rc<BigInt>),
}

/// An integer's low `bits` bits (ToInt8, ToUint16, ToInt32 and the others before their sign is read).
fn modulo(x: f64, bits: u32) -> u64 {
    if !x.is_finite() {
        return 0;
    }
    let m = 2f64.powi(bits as i32);
    x.trunc().rem_euclid(m) as u64
}

/// ToUint8Clamp: clamped to 0..255, rounded half to even.
fn clamp(x: f64) -> u8 {
    if x.is_nan() || x <= 0.0 {
        return 0;
    }
    if x >= 255.0 {
        return 255;
    }
    let f = x.floor();
    let r = if x - f > 0.5 || (x - f == 0.5 && f % 2.0 == 1.0) {
        f + 1.0
    } else {
        f
    };
    r as u8
}

/// What a `Kind::Bytes` object is.
pub enum Bytes {
    /// An `ArrayBuffer`.
    Buffer(Buf),
    /// A typed array.
    Array(View),
    /// A `DataView`; its `length` is in bytes.
    Data(View),
}

/// An `ArrayBuffer`: its bytes, the size it may grow to when it is resizable, and whether `transfer` took its
/// bytes away (detached it).
pub struct Buf {
    pub store: Store,
    pub max: Option<usize>,
    pub detached: bool,
}

/// A window on a buffer: the buffer object (what `.buffer` gives), its bytes, where the window starts, and how many
/// items it has, or `None` for a window that follows a resizable buffer's end.
pub struct View {
    pub ty: Ty,
    pub buffer: O,
    pub store: Store,
    pub offset: usize,
    pub length: Option<usize>,
}

impl View {
    /// Whether the window lies past the end of the bytes (a buffer that shrank or was detached).
    pub fn out_of_bounds(&self) -> bool {
        let bytes = self.store.borrow().len();
        let detached =
            matches!(&self.buffer.0.borrow().kind, Kind::Bytes(b) if matches!(&**b, Bytes::Buffer(f) if f.detached));
        detached
            || match self.length {
                Some(n) => self.offset + n * self.ty.size() > bytes,
                None => self.offset > bytes,
            }
    }

    /// The number of items, none of which may lie past the end of the bytes.
    pub fn len(&self) -> usize {
        let bytes = self.store.borrow().len();
        match self.length {
            Some(n) if self.offset + n * self.ty.size() <= bytes => n,
            None if self.offset <= bytes => (bytes - self.offset) / self.ty.size(),
            _ => 0,
        }
    }
    pub fn get(&self, i: usize) -> Option<V> {
        if i >= self.len() {
            return None;
        }
        let s = self.ty.size();
        let b = self.store.borrow();
        Some(self.ty.read(&b[self.offset + i * s..]))
    }
    fn put(&self, i: usize, e: &Elem) {
        if i < self.len() {
            let s = self.ty.size();
            self.ty.write(&mut self.store.borrow_mut()[self.offset + i * s..], e);
        }
    }
    fn values(&self) -> Vec<V> {
        (0..self.len()).filter_map(|i| self.get(i)).collect()
    }
}

/// CanonicalNumericIndexString: the number a key spells exactly as `String(n)` writes it.
pub fn numeric_key(key: &str) -> Option<f64> {
    let first = *key.as_bytes().first()?;
    if !(first.is_ascii_digit() || first == b'-' || first == b'I' || first == b'N') {
        return None;
    }
    if key == "-0" {
        return Some(-0.0);
    }
    let n = str_to_num(key);
    (num_to_str(n) == key).then_some(n)
}

/// A numeric key as an item's place in a view of `len` items, when it is one.
fn place(n: f64, len: usize) -> Option<usize> {
    (n.fract() == 0.0 && !(n == 0.0 && n.is_sign_negative()) && n >= 0.0 && n < len as f64).then_some(n as usize)
}

/// The view of a typed array object.
fn with_view<T>(o: &O, f: impl FnOnce(&View) -> T) -> Option<T> {
    match &o.0.borrow().kind {
        Kind::Bytes(b) => match &**b {
            Bytes::Array(v) => Some(f(v)),
            _ => None,
        },
        _ => None,
    }
}

/// The names of the natives this module answers.
pub fn is_typed_native(name: &str) -> bool {
    let prefix = name.split('.').next().unwrap_or(name);
    matches!(
        prefix,
        "ta" | "ab"
            | "dv"
            | "ArrayBuffer"
            | "DataView"
            | "%TypedArray%"
            | "TextEncoder"
            | "TextDecoder"
            | "te"
            | "td"
            | "atob"
            | "btoa"
            | "WeakRef"
            | "wr"
            | "escape"
            | "unescape"
    ) || TYPED.contains(&prefix)
}

/// The prototypes this module makes, which are objects rather than functions.
pub fn is_typed_object(name: &str) -> bool {
    matches!(
        name,
        "%TypedArray%.prototype"
            | "ArrayBuffer.prototype"
            | "DataView.prototype"
            | "TextEncoder.prototype"
            | "TextDecoder.prototype"
            | "WeakRef.prototype"
    ) || name.strip_suffix(".prototype").is_some_and(|c| TYPED.contains(&c))
}

/// The `length` of a native of this module.
pub fn native_length(name: &str) -> Option<u8> {
    Some(match name {
        n if TYPED.contains(&n) => 3,
        "%TypedArray%" | "TextEncoder" | "%TypedArray%.of" => 0,
        "ArrayBuffer" | "DataView" | "ArrayBuffer.isView" | "WeakRef" | "TextDecoder" => 1,
        "%TypedArray%.from" => 1,
        "atob" | "btoa" | "escape" | "unescape" => 1,
        "ab.resize" => 1,
        "ab.transfer" | "ab.transferToFixedLength" => 0,
        "ta.set" | "ta.fill" | "ta.slice" | "ta.subarray" | "ta.with" | "ta.copyWithin" | "ab.slice" => 2,
        "ta.entries" | "ta.keys" | "ta.values" | "ta.reverse" | "ta.toReversed" | "ta.toLocaleString" => 0,
        n if n.starts_with("ta.get.") || n.starts_with("ab.get.") || n.starts_with("dv.get.") => 0,
        "wr.deref" | "te.encoding" | "td.encoding" | "td.fatal" | "td.ignoreBOM" => 0,
        "te.encode" | "td.decode" => 0,
        "te.encodeInto" => 2,
        n if n.starts_with("dv.get") => 1,
        n if n.starts_with("dv.set") => 2,
        n if n.starts_with("ta.") => 1,
        _ => return None,
    })
}

/// The methods of `%TypedArray%.prototype` that read the items as `Array.prototype`'s methods do.
const ARRAY_LIKE: [&str; 14] = [
    "at",
    "every",
    "find",
    "findIndex",
    "findLast",
    "findLastIndex",
    "forEach",
    "includes",
    "indexOf",
    "join",
    "lastIndexOf",
    "reduce",
    "reduceRight",
    "some",
];

const OWN: [&str; 16] = [
    "copyWithin",
    "entries",
    "fill",
    "filter",
    "keys",
    "map",
    "reverse",
    "set",
    "slice",
    "sort",
    "subarray",
    "toLocaleString",
    "toReversed",
    "toSorted",
    "values",
    "with",
];

/// The getters and setters of `DataView.prototype`, by type.
const DV: [(&str, Ty); 10] = [
    ("Int8", Ty::I8),
    ("Uint8", Ty::U8),
    ("Int16", Ty::I16),
    ("Uint16", Ty::U16),
    ("Int32", Ty::I32),
    ("Uint32", Ty::U32),
    ("Float32", Ty::F32),
    ("Float64", Ty::F64),
    ("BigInt64", Ty::I64),
    ("BigUint64", Ty::U64),
];

fn leak(s: String) -> &'static str {
    // The natives are named by static strings; these few names are made once per process.
    thread_local! {
        static NAMES: RefCell<Vec<&'static str>> = const { RefCell::new(Vec::new()) };
    }
    NAMES.with(|n| {
        let mut n = n.borrow_mut();
        if let Some(found) = n.iter().find(|x| ***x == *s) {
            return *found;
        }
        let made: &'static str = Box::leak(s.into_boxed_str());
        n.push(made);
        made
    })
}

impl Interp<'_> {
    // ---- the built-in objects ----------------------------------------------------------------------------------

    /// Gives a built-in of this module its own properties; `false` for a name that is not one.
    pub(crate) fn realize_typed(&self, name: &'static str, o: &O) -> bool {
        let fixed = |o: &O, k: &str, v: V| put(o, k, v, FIXED);
        match name {
            "%TypedArray%" => {
                put(o, "length", V::Num(0.0), META);
                put(o, "name", V::str("TypedArray"), META);
                fixed(o, "prototype", self.native("%TypedArray%.prototype"));
                self.proto_method(o, "from", "%TypedArray%.from", 1);
                self.proto_method(o, "of", "%TypedArray%.of", 0);
                self.accessor(o, "@@Symbol.species", "species", None);
            }
            "%TypedArray%.prototype" => {
                o.0.borrow_mut().proto = self.native("Object.prototype").obj().cloned();
                put(o, "constructor", self.native("%TypedArray%"), METHOD);
                for k in ["buffer", "byteLength", "byteOffset", "length"] {
                    self.accessor(o, k, leak(format!("ta.get.{k}")), None);
                }
                self.accessor(o, "@@Symbol.toStringTag", "ta.get.tag", None);
                for k in ARRAY_LIKE.iter().chain(OWN.iter()) {
                    let n = leak(format!("ta.{k}"));
                    self.proto_method(o, k, n, native_length(n).unwrap_or(0) as u32);
                }
                // The same function objects as `Array.prototype`'s.
                put(
                    o,
                    "toString",
                    self.get_str(&self.native("Array.prototype"), "toString")
                        .unwrap_or(V::Undef),
                    METHOD,
                );
                let values = self.get_str(&V::Obj(o.clone()), "values").unwrap_or(V::Undef);
                put(o, "@@Symbol.iterator", values, METHOD);
            }
            n if Ty::of(n).is_some() => {
                let ty = Ty::of(n).unwrap();
                o.0.borrow_mut().proto = self.native("%TypedArray%").obj().cloned();
                fixed(o, "prototype", self.native(ty.proto()));
                fixed(o, "BYTES_PER_ELEMENT", V::Num(ty.size() as f64));
            }
            n if n.strip_suffix(".prototype").and_then(Ty::of).is_some() => {
                let ty = n.strip_suffix(".prototype").and_then(Ty::of).unwrap();
                o.0.borrow_mut().proto = self.native("%TypedArray%.prototype").obj().cloned();
                put(o, "constructor", self.native(ty.name()), METHOD);
                fixed(o, "BYTES_PER_ELEMENT", V::Num(ty.size() as f64));
            }
            "ArrayBuffer" => {
                fixed(o, "prototype", self.native("ArrayBuffer.prototype"));
                self.proto_method(o, "isView", "ArrayBuffer.isView", 1);
                self.accessor(o, "@@Symbol.species", "species", None);
            }
            "ArrayBuffer.prototype" => {
                o.0.borrow_mut().proto = self.native("Object.prototype").obj().cloned();
                put(o, "constructor", self.native("ArrayBuffer"), METHOD);
                for k in ["byteLength", "maxByteLength", "resizable", "detached"] {
                    self.accessor(o, k, leak(format!("ab.get.{k}")), None);
                }
                self.proto_method(o, "slice", "ab.slice", 2);
                self.proto_method(o, "resize", "ab.resize", 1);
                self.proto_method(o, "transfer", "ab.transfer", 0);
                self.proto_method(o, "transferToFixedLength", "ab.transferToFixedLength", 0);
                put(o, "@@Symbol.toStringTag", V::str("ArrayBuffer"), NO_ENUM | NO_WRITE);
            }
            "DataView" => fixed(o, "prototype", self.native("DataView.prototype")),
            "DataView.prototype" => {
                o.0.borrow_mut().proto = self.native("Object.prototype").obj().cloned();
                put(o, "constructor", self.native("DataView"), METHOD);
                for k in ["buffer", "byteLength", "byteOffset"] {
                    self.accessor(o, k, leak(format!("dv.get.{k}")), None);
                }
                for (t, _) in DV {
                    self.proto_method(o, &format!("get{t}"), leak(format!("dv.get{t}")), 1);
                    self.proto_method(o, &format!("set{t}"), leak(format!("dv.set{t}")), 2);
                }
                put(o, "@@Symbol.toStringTag", V::str("DataView"), NO_ENUM | NO_WRITE);
            }
            "TextEncoder" => fixed(o, "prototype", self.native("TextEncoder.prototype")),
            "TextEncoder.prototype" => {
                o.0.borrow_mut().proto = self.native("Object.prototype").obj().cloned();
                put(o, "constructor", self.native("TextEncoder"), METHOD);
                self.accessor(o, "encoding", "te.encoding", None);
                self.proto_method(o, "encode", "te.encode", 0);
                self.proto_method(o, "encodeInto", "te.encodeInto", 2);
                put(o, "@@Symbol.toStringTag", V::str("TextEncoder"), NO_ENUM | NO_WRITE);
            }
            "TextDecoder" => fixed(o, "prototype", self.native("TextDecoder.prototype")),
            "TextDecoder.prototype" => {
                o.0.borrow_mut().proto = self.native("Object.prototype").obj().cloned();
                put(o, "constructor", self.native("TextDecoder"), METHOD);
                for k in ["encoding", "fatal", "ignoreBOM"] {
                    self.accessor(o, k, leak(format!("td.{k}")), None);
                }
                self.proto_method(o, "decode", "td.decode", 0);
                put(o, "@@Symbol.toStringTag", V::str("TextDecoder"), NO_ENUM | NO_WRITE);
            }
            "WeakRef" => fixed(o, "prototype", self.native("WeakRef.prototype")),
            "WeakRef.prototype" => {
                o.0.borrow_mut().proto = self.native("Object.prototype").obj().cloned();
                put(o, "constructor", self.native("WeakRef"), METHOD);
                self.proto_method(o, "deref", "wr.deref", 0);
                put(o, "@@Symbol.toStringTag", V::str("WeakRef"), NO_ENUM | NO_WRITE);
            }
            _ => return false,
        }
        true
    }

    fn proto_method(&self, o: &O, key: &str, native: &'static str, len: u32) {
        self.builtin_method(o, key, native, len);
    }

    fn accessor(&self, o: &O, key: &str, getter: &'static str, setter: Option<&'static str>) {
        let g = self.native(getter);
        if let V::Obj(f) = &g {
            let shown = match key.strip_prefix("@@") {
                Some(s) => format!("get [{s}]"),
                None => format!("get {key}"),
            };
            put(f, "name", V::Str(Str::from(shown)), META);
            put(f, "length", V::Num(0.0), META);
        }
        let mut d = o.0.borrow_mut();
        d.props.insert(
            super::props::intern(key),
            Slot::Accessor(Some(g), setter.map(|s| self.native(s))),
        );
        d.set_attr(key, NO_ENUM);
    }

    // ---- items as properties -----------------------------------------------------------------------------------

    /// `o[key]` for a typed array and a numeric key: the item, or `undefined` out of range. `None` for anything
    /// else, which is read as any property is.
    #[inline]
    pub(crate) fn typed_get(&self, o: &O, key: &str) -> Option<V> {
        if !matches!(o.0.borrow().kind, Kind::Bytes(_)) {
            return None;
        }
        let n = numeric_key(key)?;
        with_view(o, |v| place(n, v.len()).and_then(|i| v.get(i)).unwrap_or(V::Undef))
    }

    /// `o[n]` for a typed array and a number.
    #[inline]
    pub(crate) fn typed_get_num(&self, o: &O, n: f64) -> Option<V> {
        with_view(o, |v| place(n, v.len()).and_then(|i| v.get(i)).unwrap_or(V::Undef))
    }

    /// Whether `o` is a typed array and `key` names a place it has (`Some(true)`) or a numeric key it does not.
    pub(crate) fn typed_has(&self, o: &O, key: &str) -> Option<bool> {
        if !matches!(o.0.borrow().kind, Kind::Bytes(_)) {
            return None;
        }
        let n = numeric_key(key)?;
        with_view(o, |v| place(n, v.len()).is_some())
    }

    /// `o[key] = value` for a typed array and a numeric key: the value is converted, then stored when the key is
    /// in range. `None` for anything else.
    pub(crate) fn typed_set(&self, o: &O, key: &str, value: &V) -> R<Option<()>> {
        let Some(n) = numeric_key(key) else { return Ok(None) };
        let Some(ty) = with_view(o, |v| v.ty) else {
            return Ok(None);
        };
        let e = self.elem(ty, value)?;
        with_view(o, |v| {
            if let Some(i) = place(n, v.len()) {
                v.put(i, &e);
            }
        });
        Ok(Some(()))
    }

    /// The number of items of a typed array, for its own keys; `None` for anything else.
    pub fn typed_len(o: &O) -> Option<usize> {
        with_view(o, |v| v.len())
    }

    /// `[[DefineOwnProperty]]` of a typed array for a numeric key: `Some(false)` when it is refused.
    pub(crate) fn typed_define(&self, o: &O, key: &str, desc: &super::intrinsics::Desc) -> R<Option<bool>> {
        if !matches!(o.0.borrow().kind, Kind::Bytes(_)) {
            return Ok(None);
        }
        let Some(n) = numeric_key(key) else { return Ok(None) };
        let Some(len) = Interp::typed_len(o) else {
            return Ok(None);
        };
        let Some(_) = place(n, len) else { return Ok(Some(false)) };
        if desc.configurable == Some(false)
            || desc.enumerable == Some(false)
            || desc.get.is_some()
            || desc.set.is_some()
            || desc.writable == Some(false)
        {
            return Ok(Some(false));
        }
        if let Some(v) = &desc.value {
            self.typed_set(o, key, v)?;
        }
        Ok(Some(true))
    }

    /// A value converted for a typed array of type `ty` (ToNumber, or ToBigInt for the 64-bit types).
    pub(crate) fn elem(&self, ty: Ty, v: &V) -> R<Elem> {
        Ok(if ty.big() {
            Elem::Big(self.to_bigint(v)?)
        } else {
            Elem::Num(self.to_num(v)?)
        })
    }

    /// The items of a typed array, read in order; `None` for anything else.
    /// The item at `i` of a typed array, `None` past its end.
    pub(crate) fn typed_at(o: &O, i: usize) -> Option<V> {
        with_view(o, |v| v.get(i)).flatten()
    }

    pub(crate) fn typed_values(o: &O) -> Option<Vec<V>> {
        with_view(o, View::values)
    }

    // ---- making them -------------------------------------------------------------------------------------------

    /// ToIndex: a whole number from 0 to 2^53 - 1, `undefined` being 0.
    fn to_byte_index(&self, v: &V, what: &str) -> R<usize> {
        if matches!(v, V::Undef) {
            return Ok(0);
        }
        let n = self.to_num(v)?;
        let n = if n.is_nan() { 0.0 } else { n.trunc() };
        if !(0.0..=9007199254740991.0).contains(&n) {
            return self.range(&format!("Invalid {what}: {}", num_to_str(n)));
        }
        Ok(n as usize)
    }

    fn range<T>(&self, msg: &str) -> R<T> {
        Err(Ctl::Throw(self.error("RangeError", msg)))
    }

    /// A zeroed buffer of `len` bytes.
    fn new_store(&self, len: usize) -> R<Store> {
        if len > MAX_BYTES {
            return self.range("Array buffer allocation failed");
        }
        self.charge(len)?;
        Ok(Rc::new(RefCell::new(vec![0; len])))
    }

    fn buffer_object(&self, store: Store, proto: Option<O>) -> O {
        self.buffer_of(store, None, proto)
    }

    fn buffer_of(&self, store: Store, max: Option<usize>, proto: Option<O>) -> O {
        let proto = proto.or_else(|| self.native("ArrayBuffer.prototype").obj().cloned());
        O::new(
            Kind::Bytes(Box::new(Bytes::Buffer(Buf {
                store,
                max,
                detached: false,
            }))),
            proto,
        )
    }

    /// A typed array of `ty` over `buffer`.
    fn typed_object(
        &self,
        ty: Ty,
        buffer: O,
        store: Store,
        offset: usize,
        length: Option<usize>,
        proto: Option<O>,
    ) -> O {
        let proto = proto.or_else(|| self.native(ty.proto()).obj().cloned());
        O::new(
            Kind::Bytes(Box::new(Bytes::Array(View {
                ty,
                buffer,
                store,
                offset,
                length,
            }))),
            proto,
        )
    }

    /// A new typed array of `ty` with `len` zeroed items.
    pub(crate) fn new_typed(&self, ty: Ty, len: usize, proto: Option<O>) -> R<O> {
        let bytes = len.checked_mul(ty.size()).filter(|b| *b <= MAX_BYTES);
        let Some(bytes) = bytes else {
            return self.range(&format!("Invalid typed array length: {len}"));
        };
        let store = self.new_store(bytes)?;
        let buffer = self.buffer_object(store.clone(), None);
        Ok(self.typed_object(ty, buffer, store, 0, Some(len), proto))
    }

    /// The bytes of a buffer object.
    fn store_of(o: &O) -> Option<Store> {
        Interp::buf_of(o).map(|(s, _, _)| s)
    }

    /// The bytes of a buffer object, the size it may grow to, and whether it is detached.
    fn buf_of(o: &O) -> Option<(Store, Option<usize>, bool)> {
        match &o.0.borrow().kind {
            Kind::Bytes(b) => match &**b {
                Bytes::Buffer(f) => Some((f.store.clone(), f.max, f.detached)),
                _ => None,
            },
            _ => None,
        }
    }

    /// `new <TypedArray>(...)`, with the prototype of the class being constructed.
    pub(crate) fn construct_typed(&self, ty: Ty, args: &[V], proto: Option<O>) -> R<O> {
        let a = |i: usize| args.get(i).cloned().unwrap_or(V::Undef);
        let first = a(0);
        let Some(src) = first.obj().filter(|_| super::intrinsics::is_object(&first)).cloned() else {
            let len = self.to_byte_index(&first, "typed array length")?;
            return self.new_typed(ty, len, proto);
        };
        // Over a buffer: a window at `byteOffset` of `length` items, or to the end.
        if let Some((store, max, _)) = Interp::buf_of(&src) {
            let offset = self.to_byte_index(&a(1), "typed array offset")?;
            if offset % ty.size() != 0 {
                return self.range(&format!(
                    "start offset of {} should be a multiple of {}",
                    ty.name(),
                    ty.size()
                ));
            }
            let n = if matches!(a(2), V::Undef) {
                None
            } else {
                Some(self.to_byte_index(&a(2), "typed array length")?)
            };
            if Interp::buf_of(&src).is_some_and(|(_, _, d)| d) {
                return self.type_error("Cannot perform Construct on a detached ArrayBuffer");
            }
            let bytes = store.borrow().len();
            if n.is_none() && max.is_some() {
                if offset > bytes {
                    return self.range(&format!("Start offset {offset} is outside the bounds of the buffer"));
                }
                return Ok(self.typed_object(ty, src, store, offset, None, proto));
            }
            let length = if n.is_none() {
                if bytes % ty.size() != 0 {
                    return self.range(&format!(
                        "byte length of {} should be a multiple of {}",
                        ty.name(),
                        ty.size()
                    ));
                }
                if offset > bytes {
                    return self.range(&format!("Start offset {offset} is outside the bounds of the buffer"));
                }
                (bytes - offset) / ty.size()
            } else {
                let n = n.unwrap_or(0);
                if offset + n * ty.size() > bytes {
                    return self.range(&format!("Invalid typed array length: {n}"));
                }
                n
            };
            return Ok(self.typed_object(ty, src, store, offset, Some(length), proto));
        }
        // From another typed array: its items, of the same kind of number.
        // Item by item, so no list of every value is made on the way.
        if let Some((from_ty, len)) = with_view(&src, |v| (v.ty, v.len())) {
            if from_ty.big() != ty.big() {
                return self.type_error("Cannot mix BigInt and other types, use explicit conversions");
            }
            let o = self.new_typed(ty, len, proto)?;
            for i in 0..len {
                let e = self.elem(ty, &Interp::typed_at(&src, i).unwrap_or(V::Undef))?;
                with_view(&o, |view| view.put(i, &e));
            }
            return Ok(o);
        }
        // From an iterable, or else an array-like object.
        let m = self.get_str(&first, "@@Symbol.iterator")?;
        let values = if !m.is_nullish() {
            if m.type_of() != "function" {
                return self.type_error(format!("{} is not a function", self.describe(&m)));
            }
            self.iterate(&first)?
        } else {
            // An array-like object: its length first, then each item written as it is read.
            let len = self.to_num(&self.get_str(&first, "length")?)?;
            let len = if len.is_nan() || len <= 0.0 {
                0
            } else {
                len.min(9007199254740991.0) as usize
            };
            let o = self.new_typed(ty, len, proto)?;
            for i in 0..len {
                let e = self.elem(ty, &self.get_str(&first, &i.to_string())?)?;
                with_view(&o, |view| view.put(i, &e));
            }
            return Ok(o);
        };
        self.typed_from_values(ty, &values, proto)
    }

    fn items_of_array_like(&self, v: &V) -> R<Vec<V>> {
        let len = self.to_num(&self.get_str(v, "length")?)?;
        let len = if len.is_nan() || len <= 0.0 {
            0
        } else {
            len.min(9007199254740991.0) as usize
        };
        if len > MAX_BYTES {
            return self.range(&format!("Invalid typed array length: {len}"));
        }
        self.charge(len.saturating_mul(std::mem::size_of::<V>()))?;
        let mut out = Vec::with_capacity(len);
        for i in 0..len {
            out.push(self.get_str(v, &i.to_string())?);
        }
        Ok(out)
    }

    fn typed_from_values(&self, ty: Ty, values: &[V], proto: Option<O>) -> R<O> {
        let o = self.new_typed(ty, values.len(), proto)?;
        for (i, v) in values.iter().enumerate() {
            let e = self.elem(ty, v)?;
            with_view(&o, |view| view.put(i, &e));
        }
        Ok(o)
    }

    /// `new ArrayBuffer(length)`, `new DataView(buffer, offset, length)`, `new TextEncoder()` and the others,
    /// with the prototype of the class being constructed.
    pub(crate) fn construct_binary(&self, n: &str, args: &[V], proto: Option<O>) -> R<V> {
        let a = |i: usize| args.get(i).cloned().unwrap_or(V::Undef);
        if let Some(ty) = Ty::of(n) {
            return Ok(V::Obj(self.construct_typed(ty, args, proto)?));
        }
        Ok(match n {
            "%TypedArray%" => return self.type_error("Abstract class TypedArray not directly constructable"),
            "ArrayBuffer" => {
                let len = self.to_byte_index(&a(0), "array buffer length")?;
                let max = if super::intrinsics::is_object(&a(1)) {
                    match self.get_str(&a(1), "maxByteLength")? {
                        V::Undef => None,
                        m => Some(self.to_byte_index(&m, "array buffer max length")?),
                    }
                } else {
                    None
                };
                if max.is_some_and(|m| len > m) {
                    return self.range("Invalid array buffer max length");
                }
                if max.is_some_and(|m| m > MAX_BYTES) {
                    return self.range("Invalid array buffer max length");
                }
                V::Obj(self.buffer_of(self.new_store(len)?, max, proto))
            }
            "DataView" => {
                let Some((store, max, _)) = a(0).obj().and_then(Interp::buf_of) else {
                    return self.type_error("First argument to DataView constructor must be an ArrayBuffer");
                };
                let offset = self.to_byte_index(&a(1), "DataView offset")?;
                let n = if matches!(a(2), V::Undef) {
                    None
                } else {
                    Some(self.to_byte_index(&a(2), "DataView length")?)
                };
                if a(0).obj().and_then(Interp::buf_of).is_some_and(|(_, _, d)| d) {
                    return self.type_error("Cannot perform DataView constructor on a detached ArrayBuffer");
                }
                let bytes = store.borrow().len();
                if offset > bytes {
                    return self.range(&format!("Start offset {offset} is outside the bounds of the buffer"));
                }
                let length = match n {
                    None if max.is_some() => None,
                    None => Some(bytes - offset),
                    Some(l) => {
                        if offset + l > bytes {
                            return self.range(&format!("Invalid DataView length {l}"));
                        }
                        Some(l)
                    }
                };
                let proto = proto.or_else(|| self.native("DataView.prototype").obj().cloned());
                let buffer = a(0).obj().cloned().expect("a buffer");
                V::Obj(O::new(
                    Kind::Bytes(Box::new(Bytes::Data(View {
                        ty: Ty::U8,
                        buffer,
                        store,
                        offset,
                        length,
                    }))),
                    proto,
                ))
            }
            "TextEncoder" => {
                let proto = proto.or_else(|| self.native("TextEncoder.prototype").obj().cloned());
                V::Obj(O::new(Kind::Plain, proto))
            }
            "TextDecoder" => {
                let label = match a(0) {
                    V::Undef => Rc::from("utf-8"),
                    v => Rc::from(self.to_str(&v)?.trim().to_ascii_lowercase()),
                };
                if !matches!(&*label, "utf-8" | "utf8" | "unicode-1-1-utf-8") {
                    return self.range(&format!("The \"{label}\" encoding is not supported"));
                }
                let fatal = !a(1).is_nullish() && self.get_str(&a(1), "fatal")?.truthy();
                let bom = !a(1).is_nullish() && self.get_str(&a(1), "ignoreBOM")?.truthy();
                let proto = proto.or_else(|| self.native("TextDecoder.prototype").obj().cloned());
                let o = O::new(Kind::Plain, proto);
                o.set_own("@@[[fatal]]", V::Bool(fatal));
                o.set_own("@@[[ignoreBOM]]", V::Bool(bom));
                o.hide("@@[[fatal]]");
                o.hide("@@[[ignoreBOM]]");
                V::Obj(o)
            }
            "WeakRef" => {
                let target = a(0);
                let ok = super::intrinsics::is_object(&target)
                    || matches!(&target, V::Obj(s) if matches!(s.0.borrow().kind, Kind::Symbol(_)));
                if !ok {
                    return self.type_error("WeakRef: invalid target");
                }
                // Held as a weak set holds its values: the collector drops it once nothing else reaches it.
                let proto = proto.or_else(|| self.native("WeakRef.prototype").obj().cloned());
                let o = O::new(Kind::Set(Box::new(super::table::Table::from_entries([target]))), proto);
                super::value::Heap::weak_container(&o);
                V::Obj(o)
            }
            _ => return self.unsupported(format!("new {n}()")),
        })
    }

    /// What `this` must be for a method of `%TypedArray%.prototype`.
    fn this_view<T>(&self, this: &V, name: &str, f: impl FnOnce(&View) -> T) -> R<T> {
        match this.obj().and_then(|o| with_view(o, f)) {
            Some(t) => Ok(t),
            None => self.type_error(format!("this is not a typed array ({name})")),
        }
    }

    /// A new typed array made as `this`'s constructor makes one (`TypedArraySpeciesCreate`), of `len` items.
    fn species_typed(&self, this: &V, len: usize) -> R<O> {
        let (ty, _) = self.this_view(this, "species", |v| (v.ty, ()))?;
        let ctor = self.get_str(this, "constructor")?;
        let default = self.native(ty.name());
        let species = match &ctor {
            V::Undef => default.clone(),
            V::Obj(_) if super::intrinsics::is_object(&ctor) => match self.get_str(&ctor, "@@Symbol.species")? {
                V::Undef | V::Null => default.clone(),
                s => s,
            },
            _ => return self.type_error("object.constructor is not an object"),
        };
        if matches!((&species, &default), (V::Obj(a), V::Obj(b)) if a.ptr_eq(b)) {
            return self.new_typed(ty, len, None);
        }
        let made = self.construct(&species, vec![V::Num(len as f64)])?;
        match made.obj().filter(|o| Interp::typed_len(o).is_some()) {
            Some(o) => {
                if Interp::typed_len(o).unwrap_or(0) < len {
                    return self.type_error("the species constructor made a typed array too short");
                }
                let made_ty = with_view(o, |v| v.ty).unwrap_or(ty);
                if made_ty.big() != ty.big() {
                    return self.type_error("Content type of the new typed array does not match");
                }
                Ok(o.clone())
            }
            None => self.type_error("the species constructor did not make a typed array"),
        }
    }

    /// Writes `values` into the typed array `o`, from place 0.
    fn fill_from(&self, o: &O, values: &[V]) -> R<()> {
        let ty = with_view(o, |v| v.ty).unwrap_or(Ty::U8);
        for (i, v) in values.iter().enumerate() {
            let e = self.elem(ty, v)?;
            with_view(o, |view| view.put(i, &e));
        }
        Ok(())
    }

    /// A relative index (`slice`, `fill`, `subarray`): from the end when negative, clamped to `0..=len`.
    fn relative(&self, v: &V, len: usize, default: f64) -> R<usize> {
        let n = if matches!(v, V::Undef) {
            default
        } else {
            self.to_num(v)?
        };
        let n = if n.is_nan() { 0.0 } else { n.trunc() };
        Ok(if n < 0.0 {
            (len as f64 + n).max(0.0) as usize
        } else {
            n.min(len as f64) as usize
        })
    }

    // ---- the methods -------------------------------------------------------------------------------------------

    pub(crate) fn typed_native(&self, name: &'static str, this: &V, args: &[V]) -> R<V> {
        let a = |i: usize| args.get(i).cloned().unwrap_or(V::Undef);
        if TYPED.contains(&name)
            || matches!(
                name,
                "ArrayBuffer" | "DataView" | "TextEncoder" | "TextDecoder" | "WeakRef"
            )
        {
            return self.type_error(format!("Constructor {name} requires 'new'"));
        }
        if name == "%TypedArray%" {
            return self.type_error("Abstract class TypedArray not directly constructable");
        }
        if let Some(m) = name.strip_prefix("ta.") {
            return self.typed_method(name, m, this, args);
        }
        if let Some(m) = name.strip_prefix("dv.") {
            return self.data_view_method(m, this, args);
        }
        Ok(match name {
            "%TypedArray%.from" | "%TypedArray%.of" => {
                let values = if name.ends_with("of") {
                    args.to_vec()
                } else {
                    let f = a(1);
                    if !matches!(f, V::Undef) && f.type_of() != "function" {
                        return self.type_error(format!("{} is not a function", self.describe(&f)));
                    }
                    let src = a(0);
                    let m = if src.is_nullish() {
                        V::Undef
                    } else {
                        self.get_str(&src, "@@Symbol.iterator")?
                    };
                    let mut values = if !m.is_nullish() {
                        self.iterate(&src)?
                    } else {
                        let o = self.to_object(&src)?;
                        self.items_of_array_like(&V::Obj(o))?
                    };
                    if !matches!(f, V::Undef) {
                        for (i, v) in values.iter_mut().enumerate() {
                            *v = self.call(&f, a(2), vec![v.clone(), V::Num(i as f64)])?;
                        }
                    }
                    values
                };
                let ty = this
                    .obj()
                    .map(|o| match &o.0.borrow().kind {
                        Kind::Native(n, _) => Ty::of(n),
                        _ => None,
                    })
                    .unwrap_or_default();
                match ty {
                    Some(ty) => V::Obj(self.typed_from_values(ty, &values, None)?),
                    None => {
                        if !this.obj().is_some_and(O::is_callable) {
                            return self.type_error("TypedArray.from: this is not a constructor");
                        }
                        let made = self.construct(this, vec![V::Num(values.len() as f64)])?;
                        let Some(o) = made.obj().filter(|o| Interp::typed_len(o).is_some()).cloned() else {
                            return self.type_error("the constructor did not make a typed array");
                        };
                        if Interp::typed_len(&o).unwrap_or(0) < values.len() {
                            return self.type_error("the constructor made a typed array too short");
                        }
                        self.fill_from(&o, &values)?;
                        made
                    }
                }
            }
            "ArrayBuffer.isView" => V::Bool(a(0).obj().is_some_and(
                |o| matches!(&o.0.borrow().kind, Kind::Bytes(b) if matches!(&**b, Bytes::Array(_) | Bytes::Data(_))),
            )),
            "ab.get.byteLength" => V::Num(self.this_buffer(this)?.borrow().len() as f64),
            "ab.get.maxByteLength" => {
                let (store, max, _) = self.this_buf(this)?;
                let len = store.borrow().len();
                V::Num(max.unwrap_or(len) as f64)
            }
            "ab.get.resizable" => V::Bool(self.this_buf(this)?.1.is_some()),
            "ab.get.detached" => V::Bool(self.this_buf(this)?.2),
            "ab.resize" => {
                let (store, max, detached) = self.this_buf(this)?;
                let Some(max) = max else {
                    return self.type_error("Method ArrayBuffer.prototype.resize called on incompatible receiver");
                };
                let n = self.to_byte_index(&a(0), "length")?;
                if detached {
                    return self.type_error("Cannot perform ArrayBuffer.prototype.resize on a detached ArrayBuffer");
                }
                if n > max {
                    return self.range("ArrayBuffer.prototype.resize: Invalid length parameter");
                }
                self.charge(n.saturating_sub(store.borrow().len()))?;
                store.borrow_mut().resize(n, 0);
                V::Undef
            }
            "ab.transfer" | "ab.transferToFixedLength" => {
                let (store, max, detached) = self.this_buf(this)?;
                let n = match a(0) {
                    V::Undef => store.borrow().len(),
                    v => self.to_byte_index(&v, "length")?,
                };
                if detached {
                    return self.type_error(format!(
                        "Cannot perform ArrayBuffer.prototype.{} on a detached ArrayBuffer",
                        &name[3..]
                    ));
                }
                let keep = if name == "ab.transfer" { max } else { None };
                if keep.is_some_and(|m| n > m) {
                    return self.range("ArrayBuffer.prototype.transfer: Invalid length parameter");
                }
                let mut bytes = std::mem::take(&mut *store.borrow_mut());
                self.charge(n.saturating_sub(bytes.len()))?;
                bytes.resize(n, 0);
                if let Some(o) = this.obj() {
                    if let Kind::Bytes(b) = &mut o.0.borrow_mut().kind {
                        if let Bytes::Buffer(f) = &mut **b {
                            f.detached = true;
                        }
                    }
                }
                V::Obj(self.buffer_of(Rc::new(RefCell::new(bytes)), keep, None))
            }
            "ab.slice" => {
                if self.this_buf(this)?.2 {
                    return self.type_error("Cannot perform ArrayBuffer.prototype.slice on a detached ArrayBuffer");
                }
                let store = self.this_buffer(this)?;
                let len = store.borrow().len();
                let start = self.relative(&a(0), len, 0.0)?;
                let end = self.relative(&a(1), len, len as f64)?;
                self.charge(end.saturating_sub(start))?;
                let bytes = store
                    .borrow()
                    .get(start..end.max(start))
                    .map(<[u8]>::to_vec)
                    .unwrap_or_default();
                V::Obj(self.buffer_object(Rc::new(RefCell::new(bytes)), None))
            }
            "te.encoding" => V::str("utf-8"),
            "te.encode" => {
                let s = match a(0) {
                    V::Undef => Str::from(""),
                    v => self.to_str(&v)?,
                };
                let o = self.new_typed(Ty::U8, s.len(), None)?;
                with_view(&o, |v| v.store.borrow_mut().copy_from_slice(s.as_bytes()));
                V::Obj(o)
            }
            "te.encodeInto" => {
                let s = self.to_str(&a(0))?;
                let Some(dest) = a(1)
                    .obj()
                    .filter(|o| with_view(o, |v| v.ty == Ty::U8) == Some(true))
                    .cloned()
                else {
                    return self.type_error("The \"dest\" argument must be an instance of Uint8Array");
                };
                let room = Interp::typed_len(&dest).unwrap_or(0);
                let (mut read, mut written) = (0usize, 0usize);
                for c in s.chars() {
                    if written + c.len_utf8() > room {
                        break;
                    }
                    let mut buf = [0u8; 4];
                    for (k, b) in c.encode_utf8(&mut buf).bytes().enumerate() {
                        with_view(&dest, |v| v.put(written + k, &Elem::Num(b as f64)));
                    }
                    written += c.len_utf8();
                    read += c.len_utf16();
                }
                let out = O::new(Kind::Plain, None);
                out.set_own("read", V::Num(read as f64));
                out.set_own("written", V::Num(written as f64));
                V::Obj(out)
            }
            "td.encoding" => V::str("utf-8"),
            "td.fatal" | "td.ignoreBOM" => {
                let key = if name == "td.fatal" {
                    "@@[[fatal]]"
                } else {
                    "@@[[ignoreBOM]]"
                };
                match this.obj().and_then(|o| o.own(key)) {
                    Some(Slot::Data(v)) => v,
                    _ => return self.type_error("not a TextDecoder"),
                }
            }
            "td.decode" => {
                let opt = |key: &str| matches!(this.obj().and_then(|o| o.own(key)), Some(Slot::Data(V::Bool(true))));
                let bytes: Vec<u8> = match a(0).obj() {
                    None => Vec::new(),
                    Some(o) => match &o.0.borrow().kind {
                        Kind::Bytes(b) => match &**b {
                            Bytes::Buffer(f) => f.store.borrow().clone(),
                            // A view past the end of its buffer (shrunk or detached) has no bytes to read.
                            // A view past the end of its buffer (shrunk or detached) has no bytes, as in Node.
                            Bytes::Array(v) | Bytes::Data(v) if v.out_of_bounds() => Vec::new(),
                            Bytes::Array(v) | Bytes::Data(v) => {
                                let n = v.len() * v.ty.size();
                                v.store
                                    .borrow()
                                    .get(v.offset..v.offset + n)
                                    .map(<[u8]>::to_vec)
                                    .unwrap_or_default()
                            }
                        },
                        _ => {
                            return self
                                .type_error("The \"input\" argument must be an ArrayBuffer or an ArrayBufferView")
                        }
                    },
                };
                let body = if !opt("@@[[ignoreBOM]]") && bytes.starts_with(&[0xef, 0xbb, 0xbf]) {
                    &bytes[3..]
                } else {
                    &bytes[..]
                };
                match std::str::from_utf8(body) {
                    Ok(s) => V::str(s),
                    Err(_) if opt("@@[[fatal]]") => {
                        return self.type_error("The encoded data was not valid for encoding utf-8")
                    }
                    Err(_) => V::Str(Str::from(String::from_utf8_lossy(body).into_owned())),
                }
            }
            "wr.deref" => match this.obj().map(|o| (o.0.borrow().proto.clone(), o.clone())) {
                Some((Some(p), o)) if self.inherits_weakref(&p) => match &o.0.borrow().kind {
                    Kind::Set(items) => items.iter().next().cloned().unwrap_or(V::Undef),
                    _ => V::Undef,
                },
                _ => return self.type_error("WeakRef.prototype.deref called on an incompatible receiver"),
            },
            "atob" => {
                let s = self.to_str(&a(0))?;
                match atob(&s) {
                    Some(t) => V::Str(Str::from(t)),
                    None => {
                        return Err(Ctl::Throw(
                            self.error("Error", "The string to be decoded is not correctly encoded."),
                        ))
                    }
                }
            }
            "btoa" => {
                let s = self.to_str(&a(0))?;
                match btoa(&s) {
                    Some(t) => V::Str(Str::from(t)),
                    None => return Err(Ctl::Throw(self.error("Error", "Invalid character"))),
                }
            }
            "escape" => V::Str(Str::from(escape(&self.to_str(&a(0))?))),
            "unescape" => V::Str(Str::from(unescape(&self.to_str(&a(0))?))),
            _ => return self.unsupported(name),
        })
    }

    fn inherits_weakref(&self, p: &O) -> bool {
        let Some(V::Obj(w)) = self.natives.borrow().get("WeakRef.prototype").cloned() else {
            return false;
        };
        let mut cur = Some(p.clone());
        while let Some(c) = cur {
            if c.ptr_eq(&w) {
                return true;
            }
            cur = c.0.borrow().proto.clone();
        }
        false
    }

    fn this_buf(&self, this: &V) -> R<(Store, Option<usize>, bool)> {
        match this.obj().and_then(Interp::buf_of) {
            Some(s) => Ok(s),
            None => self.type_error("this is not an ArrayBuffer"),
        }
    }

    fn this_buffer(&self, this: &V) -> R<Store> {
        match this.obj().and_then(Interp::store_of) {
            Some(s) => Ok(s),
            None => self.type_error("this is not an ArrayBuffer"),
        }
    }

    fn typed_method(&self, name: &'static str, m: &str, this: &V, args: &[V]) -> R<V> {
        let a = |i: usize| args.get(i).cloned().unwrap_or(V::Undef);
        if m == "get.tag" {
            return Ok(match this.obj().and_then(|o| with_view(o, |v| v.ty)) {
                Some(t) => V::str(t.name()),
                None => V::Undef,
            });
        }
        let (ty, len, offset, outside) =
            self.this_view(this, name, |v| (v.ty, v.len(), v.offset, v.out_of_bounds()))?;
        let o = this.obj().cloned().expect("a typed array");
        if outside {
            match m {
                "get.buffer" => {}
                "get.byteLength" | "get.byteOffset" | "get.length" => return Ok(V::Num(0.0)),
                _ => {
                    return self
                        .type_error("Cannot perform this operation on a typed array outside the bounds of its buffer")
                }
            }
        }
        if ARRAY_LIKE.contains(&m) {
            return self.call_native(leak(format!("a.{m}")), this.clone(), args);
        }
        Ok(match m {
            "get.buffer" => with_view(&o, |v| V::Obj(v.buffer.clone())).unwrap_or(V::Undef),
            "get.byteLength" => V::Num((len * ty.size()) as f64),
            "get.byteOffset" => V::Num(offset as f64),
            "get.length" => V::Num(len as f64),
            "values" => self.list_iter(super::generator::ListKind::Array, super::generator::Iter::Array(o, 0)),
            "keys" | "entries" => self.call_native(leak(format!("a.{m}")), this.clone(), args)?,
            "toLocaleString" => {
                let mut parts = Vec::with_capacity(len);
                for v in with_view(&o, View::values).unwrap_or_default() {
                    let f = self.get_str(&v, "toLocaleString")?;
                    let s = self.call(&f, v, vec![a(0), a(1)])?;
                    parts.push(self.to_str(&s)?.to_string());
                }
                V::Str(Str::from(parts.join(",")))
            }
            "fill" => {
                let e = self.elem(ty, &a(0))?;
                let start = self.relative(&a(1), len, 0.0)?;
                let end = self.relative(&a(2), len, len as f64)?;
                with_view(&o, |v| (start..end.max(start)).for_each(|i| v.put(i, &e)));
                this.clone()
            }
            "reverse" => {
                let mut values = with_view(&o, View::values).unwrap_or_default();
                values.reverse();
                self.fill_from(&o, &values)?;
                this.clone()
            }
            "toReversed" => {
                let mut values = with_view(&o, View::values).unwrap_or_default();
                values.reverse();
                V::Obj(self.typed_from_values(ty, &values, None)?)
            }
            "with" => {
                let rel = self.to_num(&a(0))?;
                let rel = if rel.is_nan() { 0.0 } else { rel.trunc() };
                let at = if rel < 0.0 { len as f64 + rel } else { rel };
                let e = self.elem(ty, &a(1))?;
                let now = Interp::typed_len(&o).unwrap_or(0);
                if at < 0.0 || at >= now as f64 {
                    return self.range("Invalid typed array index");
                }
                let copy = self.typed_from_values(ty, &with_view(&o, View::values).unwrap_or_default(), None)?;
                with_view(&copy, |v| v.put(at as usize, &e));
                V::Obj(copy)
            }
            "map" => {
                let f = a(0);
                if f.type_of() != "function" {
                    return self.type_error(format!("{} is not a function", self.describe(&f)));
                }
                let out = self.species_typed(this, len)?;
                for i in 0..len {
                    let v = with_view(&o, |view| view.get(i)).flatten().unwrap_or(V::Undef);
                    let r = self.call(&f, a(1), vec![v, V::Num(i as f64), this.clone()])?;
                    let out_ty = with_view(&out, |view| view.ty).unwrap_or(ty);
                    let e = self.elem(out_ty, &r)?;
                    with_view(&out, |view| view.put(i, &e));
                }
                V::Obj(out)
            }
            "filter" => {
                let f = a(0);
                if f.type_of() != "function" {
                    return self.type_error(format!("{} is not a function", self.describe(&f)));
                }
                let mut kept = Vec::new();
                for i in 0..len {
                    let v = with_view(&o, |view| view.get(i)).flatten().unwrap_or(V::Undef);
                    if self
                        .call(&f, a(1), vec![v.clone(), V::Num(i as f64), this.clone()])?
                        .truthy()
                    {
                        kept.push(v);
                    }
                }
                let out = self.species_typed(this, kept.len())?;
                self.fill_from(&out, &kept)?;
                V::Obj(out)
            }
            "slice" => {
                let start = self.relative(&a(0), len, 0.0)?;
                let end = self.relative(&a(1), len, len as f64)?;
                let count = end.saturating_sub(start);
                let out = self.species_typed(this, count)?;
                let values: Vec<V> = (start..start + count)
                    .filter_map(|i| with_view(&o, |v| v.get(i)).flatten())
                    .collect();
                self.fill_from(&out, &values)?;
                V::Obj(out)
            }
            "subarray" => {
                let start = self.relative(&a(0), len, 0.0)?;
                let end = self.relative(&a(1), len, len as f64)?;
                let count = end.saturating_sub(start);
                let buffer = with_view(&o, |v| V::Obj(v.buffer.clone())).unwrap_or(V::Undef);
                let begin = offset + start * ty.size();
                let ctor = self.get_str(this, "constructor")?;
                let default = self.native(ty.name());
                let species = match &ctor {
                    V::Undef => default.clone(),
                    _ => match self.get_str(&ctor, "@@Symbol.species")? {
                        V::Undef | V::Null => default.clone(),
                        s => s,
                    },
                };
                let tracking = with_view(&o, |v| v.length.is_none()).unwrap_or(false);
                let mut args = vec![buffer, V::Num(begin as f64)];
                if !(tracking && matches!(a(1), V::Undef)) {
                    args.push(V::Num(count as f64));
                }
                let made = self.construct(&species, args)?;
                if made.obj().is_none_or(|m| Interp::typed_len(m).is_none()) {
                    return self.type_error("the species constructor did not make a typed array");
                }
                made
            }
            "set" => {
                let at = self.to_num(&a(1))?;
                let at = if at.is_nan() { 0.0 } else { at.trunc() };
                if at < 0.0 {
                    return self.range("offset is out of bounds");
                }
                let src = a(0);
                let values = match src.obj().and_then(|s| with_view(s, |v| (v.ty, v.values()))) {
                    Some((sty, values)) => {
                        if sty.big() != ty.big() {
                            return self.type_error("Cannot mix BigInt and other types, use explicit conversions");
                        }
                        values
                    }
                    None => {
                        let s = self.to_object(&src)?;
                        let n = self.to_num(&self.get_str(&V::Obj(s.clone()), "length")?)?;
                        let n = if n.is_nan() || n < 0.0 { 0.0 } else { n.trunc() };
                        if at + n > len as f64 {
                            return self.range("offset is out of bounds");
                        }
                        for i in 0..n as usize {
                            let v = self.get_str(&V::Obj(s.clone()), &i.to_string())?;
                            let e = self.elem(ty, &v)?;
                            with_view(&o, |view| view.put(at as usize + i, &e));
                        }
                        return Ok(V::Undef);
                    }
                };
                if at + values.len() as f64 > len as f64 {
                    return self.range("offset is out of bounds");
                }
                for (i, v) in values.iter().enumerate() {
                    let e = self.elem(ty, v)?;
                    with_view(&o, |view| view.put(at as usize + i, &e));
                }
                V::Undef
            }
            "copyWithin" => {
                let target = self.relative(&a(0), len, 0.0)?;
                let start = self.relative(&a(1), len, 0.0)?;
                let end = self.relative(&a(2), len, len as f64)?;
                let count = end.saturating_sub(start).min(len.saturating_sub(target));
                // Reading the arguments may have shrunk or detached the buffer.
                if with_view(&o, View::out_of_bounds).unwrap_or(true) {
                    return self.type_error("Cannot perform %TypedArray%.prototype.copyWithin on a typed array outside the bounds of its buffer");
                }
                let now = Interp::typed_len(&o).unwrap_or(0);
                let count = count.min(now.saturating_sub(target)).min(now.saturating_sub(start));
                if count > 0 {
                    with_view(&o, |v| {
                        let s = v.ty.size();
                        let (from, to) = (v.offset + start * s, v.offset + target * s);
                        let mut b = v.store.borrow_mut();
                        if from + count * s <= b.len() && to + count * s <= b.len() {
                            b.copy_within(from..from + count * s, to);
                        }
                    });
                }
                this.clone()
            }
            "sort" | "toSorted" => {
                let f = a(0);
                if !matches!(f, V::Undef) && f.type_of() != "function" {
                    return self.type_error("The comparison function must be either a function or undefined");
                }
                let mut values = with_view(&o, View::values).unwrap_or_default();
                let mut failed = None;
                // A merge sort, stable, that stops comparing after the comparator throws.
                let cmp = |x: &V, y: &V, failed: &mut Option<Ctl>| -> std::cmp::Ordering {
                    if failed.is_some() {
                        return std::cmp::Ordering::Equal;
                    }
                    if !matches!(f, V::Undef) {
                        return match self
                            .call(&f, V::Undef, vec![x.clone(), y.clone()])
                            .and_then(|r| self.to_num(&r))
                        {
                            Ok(n) if n < 0.0 => std::cmp::Ordering::Less,
                            Ok(n) if n > 0.0 => std::cmp::Ordering::Greater,
                            Ok(_) => std::cmp::Ordering::Equal,
                            Err(e) => {
                                *failed = Some(e);
                                std::cmp::Ordering::Equal
                            }
                        };
                    }
                    numeric_order(x, y)
                };
                let mut tmp = values.clone();
                merge_sort(&mut values, &mut tmp, &mut |x, y| cmp(x, y, &mut failed));
                if let Some(e) = failed {
                    return Err(e);
                }
                if m == "toSorted" {
                    V::Obj(self.typed_from_values(ty, &values, None)?)
                } else {
                    self.fill_from(&o, &values)?;
                    this.clone()
                }
            }
            _ => return self.unsupported(name),
        })
    }

    fn data_view_method(&self, m: &str, this: &V, args: &[V]) -> R<V> {
        let a = |i: usize| args.get(i).cloned().unwrap_or(V::Undef);
        let view = this.obj().and_then(|o| match &o.0.borrow().kind {
            Kind::Bytes(b) => match &**b {
                Bytes::Data(v) => Some((v.buffer.clone(), v.store.clone(), v.offset, v.len(), v.out_of_bounds())),
                _ => None,
            },
            _ => None,
        });
        let Some((buffer, store, offset, length, outside)) = view else {
            return self.type_error(format!("DataView.prototype.{m} called on an incompatible receiver"));
        };
        Ok(match m {
            "get.buffer" => V::Obj(buffer),
            "get.byteLength" | "get.byteOffset" if outside => {
                return self.type_error("The DataView is outside the bounds of its buffer")
            }
            "get.byteLength" => V::Num(length as f64),
            "get.byteOffset" => V::Num(offset as f64),
            _ => {
                let (set, t) = match (m.strip_prefix("get"), m.strip_prefix("set")) {
                    (Some(t), _) => (false, t),
                    (_, Some(t)) => (true, t),
                    _ => return self.unsupported(format!("DataView.prototype.{m}")),
                };
                let Some(ty) = DV.iter().find(|(n, _)| *n == t).map(|(_, ty)| *ty) else {
                    return self.unsupported(format!("DataView.prototype.{m}"));
                };
                let at = self.to_byte_index(&a(0), "offset")?;
                let value = if set { Some(self.elem(ty, &a(1))?) } else { None };
                let little = if set { a(2) } else { a(1) }.truthy();
                // The conversions above may run script that resizes or detaches the buffer: the view's place and
                // size are read again after them, as the spec reads them (GetViewValue / SetViewValue).
                let now = this.obj().and_then(|o| match &o.0.borrow().kind {
                    Kind::Bytes(b) => match &**b {
                        Bytes::Data(v) => Some((v.offset, v.len(), v.out_of_bounds())),
                        _ => None,
                    },
                    _ => None,
                });
                let Some((offset, length, outside)) = now else {
                    return self.type_error("The DataView is outside the bounds of its buffer");
                };
                if outside {
                    return self.type_error("The DataView is outside the bounds of its buffer");
                }
                if at + ty.size() > length {
                    return self.range("Offset is outside the bounds of the DataView");
                }
                let start = offset + at;
                let n = ty.size();
                match value {
                    Some(e) => {
                        let mut tmp = [0u8; 8];
                        ty.write(&mut tmp, &e);
                        if !little {
                            tmp[..n].reverse();
                        }
                        match store.borrow_mut().get_mut(start..start + n) {
                            Some(place) => place.copy_from_slice(&tmp[..n]),
                            None => return self.type_error("The DataView is outside the bounds of its buffer"),
                        }
                        V::Undef
                    }
                    None => {
                        let mut tmp = [0u8; 8];
                        match store.borrow().get(start..start + n) {
                            Some(place) => tmp[..n].copy_from_slice(place),
                            None => return self.type_error("The DataView is outside the bounds of its buffer"),
                        }
                        if !little {
                            tmp[..n].reverse();
                        }
                        ty.read(&tmp)
                    }
                }
            }
        })
    }
}

/// The default order of a typed array's items: numbers ascending, -0 before +0, NaN last.
fn numeric_order(x: &V, y: &V) -> std::cmp::Ordering {
    use std::cmp::Ordering::*;
    match (x, y) {
        (V::Num(a), V::Num(b)) => {
            if a.is_nan() {
                return if b.is_nan() { Equal } else { Greater };
            }
            if b.is_nan() {
                return Less;
            }
            if a == b {
                return match (a.is_sign_negative(), b.is_sign_negative()) {
                    (true, false) => Less,
                    (false, true) => Greater,
                    _ => Equal,
                };
            }
            a.partial_cmp(b).unwrap_or(Equal)
        }
        _ => match (super::bigint::of(x), super::bigint::of(y)) {
            (Some(a), Some(b)) => a.cmp(&b),
            _ => Equal,
        },
    }
}

fn merge_sort(v: &mut [V], tmp: &mut [V], cmp: &mut impl FnMut(&V, &V) -> std::cmp::Ordering) {
    let n = v.len();
    if n < 2 {
        return;
    }
    let mid = n / 2;
    merge_sort(&mut v[..mid], &mut tmp[..mid], cmp);
    merge_sort(&mut v[mid..], &mut tmp[mid..], cmp);
    let (mut i, mut j, mut k) = (0, mid, 0);
    while i < mid && j < n {
        if cmp(&v[j], &v[i]) == std::cmp::Ordering::Less {
            tmp[k] = v[j].clone();
            j += 1;
        } else {
            tmp[k] = v[i].clone();
            i += 1;
        }
        k += 1;
    }
    while i < mid {
        tmp[k] = v[i].clone();
        i += 1;
        k += 1;
    }
    while j < n {
        tmp[k] = v[j].clone();
        j += 1;
        k += 1;
    }
    v.clone_from_slice(&tmp[..n]);
}

const B64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

/// `btoa`: Latin-1 text as base64; `None` for a character past U+00FF.
pub fn btoa(s: &str) -> Option<String> {
    let bytes: Vec<u8> = s.chars().map(|c| u8::try_from(c as u32).ok()).collect::<Option<_>>()?;
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b = [chunk[0], *chunk.get(1).unwrap_or(&0), *chunk.get(2).unwrap_or(&0)];
        let n = (b[0] as u32) << 16 | (b[1] as u32) << 8 | b[2] as u32;
        for k in 0..4 {
            if k <= chunk.len() {
                out.push(B64[(n >> (18 - 6 * k) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    Some(out)
}

/// `atob`: base64 (whitespace ignored, padding optional) as Latin-1 text; `None` when it is not base64.
pub fn atob(s: &str) -> Option<String> {
    let mut data: Vec<u8> = s
        .bytes()
        .filter(|b| !matches!(b, b' ' | b'\t' | b'\n' | b'\x0c' | b'\r'))
        .collect();
    if data.len().is_multiple_of(4) && data.ends_with(b"==") {
        data.truncate(data.len() - 2);
    } else if data.len().is_multiple_of(4) && data.ends_with(b"=") {
        data.truncate(data.len() - 1);
    }
    if data.len() % 4 == 1 {
        return None;
    }
    let mut out = String::with_capacity(data.len() * 3 / 4);
    let mut acc = 0u32;
    let mut bits = 0;
    for b in data {
        let v = B64.iter().position(|c| *c == b)? as u32;
        acc = acc << 6 | v;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push(char::from((acc >> bits & 0xff) as u8));
        }
    }
    Some(out)
}

/// `escape`: what is not a letter, a digit or one of `@*_+-./` as `%XX` or `%uXXXX`.
pub fn escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut buf = [0u16; 2];
    for c in s.chars() {
        for u in c.encode_utf16(&mut buf).iter() {
            let u = *u;
            if u < 128 && ((u as u8).is_ascii_alphanumeric() || b"@*_+-./".contains(&(u as u8))) {
                out.push(u as u8 as char);
            } else if u < 256 {
                out.push_str(&format!("%{u:02X}"));
            } else {
                out.push_str(&format!("%u{u:04X}"));
            }
        }
    }
    out
}

/// `unescape`: `%XX` and `%uXXXX` back to the characters they stand for.
pub fn unescape(s: &str) -> String {
    let units: Vec<u16> = s.encode_utf16().collect();
    let hex = |u: &[u16]| -> Option<u32> {
        u.iter().try_fold(0u32, |acc, c| {
            char::from_u32(*c as u32)?.to_digit(16).map(|d| acc * 16 + d)
        })
    };
    let mut out: Vec<u16> = Vec::with_capacity(units.len());
    let mut i = 0;
    while i < units.len() {
        if units[i] == b'%' as u16 {
            if units.get(i + 1) == Some(&(b'u' as u16)) && i + 6 <= units.len() {
                if let Some(n) = hex(&units[i + 2..i + 6]) {
                    out.push(n as u16);
                    i += 6;
                    continue;
                }
            }
            if i + 3 <= units.len() {
                if let Some(n) = hex(&units[i + 1..i + 3]) {
                    out.push(n as u16);
                    i += 3;
                    continue;
                }
            }
        }
        out.push(units[i]);
        i += 1;
    }
    String::from_utf16_lossy(&out)
}
