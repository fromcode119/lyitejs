//! Reads JSON text straight into the interpreter's values, with no `serde_json::Value` in between.
//! The result is what `V::from_json` makes of the same document: the same keys in the same order (a repeated
//! key keeps the place of its first and the value of its last), numbers as `f64`, strings as they are.

use crate::logic::jstr::Str;
use std::fmt;

use serde::de::{self, DeserializeSeed, IgnoredAny, MapAccess, SeqAccess, Visitor};

use super::props::intern;
use super::value::{Kind, Slot, O, V};
use super::Place;

/// Reads one JSON value as a `V`.
struct Val;

impl<'de> DeserializeSeed<'de> for Val {
    type Value = V;
    fn deserialize<D: de::Deserializer<'de>>(self, d: D) -> Result<V, D::Error> {
        d.deserialize_any(ValVisitor)
    }
}

struct ValVisitor;

impl<'de> Visitor<'de> for ValVisitor {
    type Value = V;

    fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("any valid JSON value")
    }
    fn visit_unit<E>(self) -> Result<V, E> {
        Ok(V::Null)
    }
    fn visit_none<E>(self) -> Result<V, E> {
        Ok(V::Null)
    }
    fn visit_bool<E>(self, b: bool) -> Result<V, E> {
        Ok(V::Bool(b))
    }
    fn visit_i64<E>(self, n: i64) -> Result<V, E> {
        Ok(V::Num(n as f64))
    }
    fn visit_u64<E>(self, n: u64) -> Result<V, E> {
        Ok(V::Num(n as f64))
    }
    fn visit_f64<E>(self, n: f64) -> Result<V, E> {
        Ok(V::Num(n))
    }
    fn visit_str<E>(self, s: &str) -> Result<V, E> {
        Ok(V::str(s))
    }
    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<V, A::Error> {
        let mut items = Vec::with_capacity(seq.size_hint().unwrap_or(0).min(4096));
        while let Some(item) = seq.next_element_seed(Val)? {
            items.push(item);
        }
        items.shrink_to_fit();
        Ok(V::Obj(O::new(Kind::Array(items), None)))
    }
    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<V, A::Error> {
        let o = O::new(Kind::Plain, None);
        while let Some(key) = map.next_key_seed(Key)? {
            let value = map.next_value_seed(Val)?;
            o.0.borrow_mut().props.insert(key, Slot::Data(value));
        }
        o.0.borrow_mut().props.shrink_to_fit();
        Ok(V::Obj(o))
    }
}

/// An object key, interned as the property names of the program are.
struct Key;

impl<'de> DeserializeSeed<'de> for Key {
    type Value = Str;
    fn deserialize<D: de::Deserializer<'de>>(self, d: D) -> Result<Str, D::Error> {
        d.deserialize_str(self)
    }
}

impl Visitor<'_> for Key {
    type Value = Str;

    fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("a string key")
    }
    fn visit_str<E>(self, s: &str) -> Result<Str, E> {
        Ok(intern(s))
    }
}

/// Reads JSON text as one `V`.
pub fn value_from_slice(text: &[u8]) -> Result<V, serde_json::Error> {
    let mut d = serde_json::Deserializer::from_slice(text);
    let v = Val.deserialize(&mut d)?;
    d.end()?;
    Ok(v)
}

/// What a `POST /logic/<entry>` body holds.
pub struct Request {
    pub args: Vec<V>,
    pub places: Vec<Place>,
    pub now: Option<f64>,
}

/// The arguments of a body, if it holds an array of them; `None` is "args" of another kind.
struct Args;

impl<'de> DeserializeSeed<'de> for Args {
    type Value = Option<Vec<V>>;
    fn deserialize<D: de::Deserializer<'de>>(self, d: D) -> Result<Self::Value, D::Error> {
        d.deserialize_any(self)
    }
}

impl<'de> Visitor<'de> for Args {
    type Value = Option<Vec<V>>;

    fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("any valid JSON value")
    }
    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
        let mut items = Vec::with_capacity(seq.size_hint().unwrap_or(0).min(4096));
        while let Some(item) = seq.next_element_seed(Val)? {
            items.push(item);
        }
        Ok(Some(items))
    }
    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
        while map.next_entry::<IgnoredAny, IgnoredAny>()?.is_some() {}
        Ok(None)
    }
    fn visit_unit<E>(self) -> Result<Self::Value, E> {
        Ok(None)
    }
    fn visit_bool<E>(self, _: bool) -> Result<Self::Value, E> {
        Ok(None)
    }
    fn visit_i64<E>(self, _: i64) -> Result<Self::Value, E> {
        Ok(None)
    }
    fn visit_u64<E>(self, _: u64) -> Result<Self::Value, E> {
        Ok(None)
    }
    fn visit_f64<E>(self, _: f64) -> Result<Self::Value, E> {
        Ok(None)
    }
    fn visit_str<E>(self, _: &str) -> Result<Self::Value, E> {
        Ok(None)
    }
}

/// The members of a body that are read: `args` straight into values, `shared` and `now` as small JSON.
struct Body {
    args: Option<Option<Vec<V>>>,
    shared: Option<serde_json::Value>,
    now: Option<serde_json::Value>,
}

impl<'de> DeserializeSeed<'de> for &mut Body {
    type Value = ();
    fn deserialize<D: de::Deserializer<'de>>(self, d: D) -> Result<(), D::Error> {
        d.deserialize_any(self)
    }
}

impl<'de> Visitor<'de> for &mut Body {
    type Value = ();

    fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("any valid JSON value")
    }
    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<(), A::Error> {
        while let Some(key) = map.next_key::<std::borrow::Cow<str>>()? {
            match &*key {
                "args" => self.args = Some(map.next_value_seed(Args)?),
                "shared" => self.shared = Some(map.next_value()?),
                "now" => self.now = Some(map.next_value()?),
                _ => {
                    map.next_value::<IgnoredAny>()?;
                }
            }
        }
        Ok(())
    }
    // A body that is not an object has no members.
    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<(), A::Error> {
        while seq.next_element::<IgnoredAny>()?.is_some() {}
        Ok(())
    }
    fn visit_unit<E>(self) -> Result<(), E> {
        Ok(())
    }
    fn visit_bool<E>(self, _: bool) -> Result<(), E> {
        Ok(())
    }
    fn visit_i64<E>(self, _: i64) -> Result<(), E> {
        Ok(())
    }
    fn visit_u64<E>(self, _: u64) -> Result<(), E> {
        Ok(())
    }
    fn visit_f64<E>(self, _: f64) -> Result<(), E> {
        Ok(())
    }
    fn visit_str<E>(self, _: &str) -> Result<(), E> {
        Ok(())
    }
}

/// Reads a `POST /logic/<entry>` body: `{"args": [...], "shared": [...], "now": <ms>}`.
/// `"shared": [{"arg": 0, "key": "translations", "name": "<stored name>"}]` places a value kept with
/// `PUT /shared/<name>` at `key` of argument `arg`.
pub fn request_from_slice(body: &[u8]) -> Result<Request, String> {
    let mut parsed = Body {
        args: None,
        shared: None,
        now: None,
    };
    let mut d = serde_json::Deserializer::from_slice(body);
    (&mut parsed)
        .deserialize(&mut d)
        .and_then(|()| d.end())
        .map_err(|error| format!("body is not JSON: {error}"))?;
    let args = match parsed.args {
        None => Vec::new(),
        Some(Some(args)) => args,
        Some(None) => return Err("\"args\" must be an array".to_string()),
    };
    let mut places = Vec::new();
    match parsed.shared {
        None => {}
        Some(serde_json::Value::Array(list)) => {
            for item in &list {
                let arg = item.get("arg").and_then(|a| a.as_u64());
                let key = item.get("key").and_then(|k| k.as_str());
                let name = item.get("name").and_then(|n| n.as_str());
                let (Some(arg), Some(key), Some(name)) = (arg, key, name) else {
                    return Err("each of \"shared\" needs \"arg\", \"key\" and \"name\"".to_string());
                };
                places.push(Place {
                    arg: arg as usize,
                    key: key.to_string(),
                    name: name.to_string(),
                });
            }
        }
        Some(_) => return Err("\"shared\" must be an array".to_string()),
    }
    let now = parsed.now.and_then(|n| n.as_f64());
    Ok(Request { args, places, now })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::logic::value::Heap;

    /// A structural dump that shows key order, kinds and the exact bits of numbers.
    fn dump(v: &V) -> String {
        match v {
            V::Undef => "undef".into(),
            V::Null => "null".into(),
            V::Bool(b) => b.to_string(),
            V::Num(n) => format!("n{:016x}", n.to_bits()),
            V::Str(s) => format!("{s:?}"),
            V::Obj(o) => {
                let d = o.0.borrow();
                match &d.kind {
                    Kind::Array(items) => format!("[{}]", items.iter().map(dump).collect::<Vec<_>>().join(",")),
                    _ => format!(
                        "{{{}}}",
                        d.props
                            .iter()
                            .map(|(k, s)| match s {
                                Slot::Data(v) => format!("{k:?}:{}", dump(v)),
                                _ => format!("{k:?}:?"),
                            })
                            .collect::<Vec<_>>()
                            .join(",")
                    ),
                }
            }
        }
    }

    #[test]
    fn reads_what_from_json_makes() {
        let text = r#"{"b":1,"10":"ten","2":[],"a":{"z":null,"y":[1,[2,[3]],{"k":true}]},"__proto__":{"x":1},
            "u":"é😀\n\"q\"","big":123456789012345678901234567890,"u64":18446744073709551615,
            "neg":-9223372036854775808,"f":-1.5e-7,"nz":-0,"nzf":-0.0,"e":1E3,"tiny":5e-324,"dup":1,"x":0,"dup":2,
            "":"empty","arr":[-0,0.1,1e308,-123456789.123456789]}"#;
        let heap = std::rc::Rc::new(Heap::default());
        let _current = Heap::enter(&heap);
        let json: serde_json::Value = serde_json::from_str(text).unwrap();
        let expected = V::from_json(&json);
        let got = value_from_slice(text.as_bytes()).unwrap();
        assert_eq!(dump(&got), dump(&expected));
        assert!(dump(&got).contains("\"dup\":n4000000000000000,\"x\""));
    }

    #[test]
    fn reads_a_request_like_the_value_path() {
        let heap = std::rc::Rc::new(Heap::default());
        let _current = Heap::enter(&heap);
        let r = request_from_slice(
            br#"{"x":[1],"args":[{"a":1},[2]],"shared":[{"arg":0,"key":"k","name":"n"}],"now":12.5}"#,
        )
        .unwrap();
        assert_eq!(r.args.len(), 2);
        assert_eq!(dump(&r.args[0]), r#"{"a":n3ff0000000000000}"#);
        assert_eq!(
            (r.places[0].arg, r.places[0].key.as_str(), r.places[0].name.as_str()),
            (0, "k", "n")
        );
        assert_eq!(r.now, Some(12.5));
        assert!(request_from_slice(b"[1]").unwrap().args.is_empty());
        assert_eq!(
            request_from_slice(br#"{"args":null}"#).err().unwrap(),
            "\"args\" must be an array"
        );
        assert_eq!(
            request_from_slice(br#"{"args":{}}"#).err().unwrap(),
            "\"args\" must be an array"
        );
        assert_eq!(
            request_from_slice(br#"{"shared":1}"#).err().unwrap(),
            "\"shared\" must be an array"
        );
        assert!(request_from_slice(br#"{"shared":[{}]}"#)
            .err()
            .unwrap()
            .starts_with("each of"));
        assert!(request_from_slice(b"{\"args\":[1,}")
            .err()
            .unwrap()
            .starts_with("body is not JSON"));
    }
}
