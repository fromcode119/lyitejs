//! Reads the nodes of a program straight from its text.
//!
//! A node is an object that names its kind first: `{"k":"call","f":…,"a":[…]}`. The decoders serde makes for such an
//! enum, and for one whose form tells its variant, first copy the whole object into a tree of their own to look for
//! the kind, at every level of the program again. Those copies are made between the nodes that stay, so once they
//! are freed they leave holes on every page of the parsed program, and a process keeps them for as long as it lives.
//! Here the kind is read, then the fields go directly into the node: nothing is copied.

use std::fmt;
use std::marker::PhantomData;

use serde::de::value::{MapAccessDeserializer, MapDeserializer, SeqAccessDeserializer};
use serde::de::{
    DeserializeSeed, Deserializer, EnumAccess, Error, IgnoredAny, IntoDeserializer, MapAccess, SeqAccess,
    VariantAccess, Visitor,
};
use serde::Deserialize;

/// The field that names a node's kind.
const KIND: &str = "k";

/// An enum written as an object with its kind in the field `k`.
pub(super) trait Node: Sized {
    /// Reads the variant the deserializer names, from its fields.
    fn variant<'de, D: Deserializer<'de>>(d: D) -> Result<Self, D::Error>;
}

/// Implements [`Node`] and `Deserialize` for enums that derive `Deserialize` with `#[serde(remote = "Self")]`: what
/// that makes reads a variant once its name is known.
macro_rules! nodes {
    ($($node:ident),*) => { $(
        impl $crate::logic::decode::Node for $node {
            fn variant<'de, D: serde::Deserializer<'de>>(d: D) -> Result<$node, D::Error> {
                $node::deserialize(d)
            }
        }
        impl<'de> serde::Deserialize<'de> for $node {
            fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<$node, D::Error> {
                $crate::logic::decode::node(d)
            }
        }
    )* };
}
pub(super) use nodes;

/// Reads a node.
pub(super) fn node<'de, T: Node, D: Deserializer<'de>>(d: D) -> Result<T, D::Error> {
    d.deserialize_map(NodeVisitor(PhantomData))
}

/// Reads a node whose object `map` is at the start of.
pub(super) fn node_in<'de, T: Node, M: MapAccess<'de>>(map: M) -> Result<T, M::Error> {
    NodeVisitor(PhantomData).visit_map(map)
}

struct NodeVisitor<T>(PhantomData<T>);

impl<'de, T: Node> Visitor<'de> for NodeVisitor<T> {
    type Value = T;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a node of the program")
    }

    fn visit_map<M: MapAccess<'de>>(self, mut map: M) -> Result<T, M::Error> {
        let Some(key) = map.next_key::<Word>()? else {
            return Err(M::Error::missing_field(KIND));
        };
        if key.text() == KIND {
            let kind = map.next_value::<Word>()?;
            return T::variant(Named { kind, fields: map });
        }
        // Written in another order (the compiler writes the kind first): the fields are kept until it is found.
        let mut fields = vec![(key.text().to_string(), map.next_value::<serde_json::Value>()?)];
        while let Some(field) = map.next_entry()? {
            fields.push(field);
        }
        let Some(at) = fields.iter().position(|(key, _)| key == KIND) else {
            return Err(M::Error::missing_field(KIND));
        };
        let kind = Word::deserialize(fields.remove(at).1).map_err(M::Error::custom)?;
        let fields = MapDeserializer::<_, serde_json::Error>::new(fields.into_iter());
        T::variant(Named { kind, fields }).map_err(M::Error::custom)
    }
}

/// A short text (a field's name, a node's kind), read without an allocation.
struct Word(smallvec::SmallVec<[u8; 16]>);

impl Word {
    fn text(&self) -> &str {
        std::str::from_utf8(&self.0).unwrap_or_default()
    }
}

impl<'de> Deserialize<'de> for Word {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Word, D::Error> {
        with_text(d, |s| Word(s.as_bytes().into()))
    }
}

/// Runs `f` on the text read, without a copy of it.
pub(super) fn with_text<'de, R, D: Deserializer<'de>>(d: D, f: impl FnOnce(&str) -> R) -> Result<R, D::Error> {
    struct Text<F>(F);
    impl<'de, R, F: FnOnce(&str) -> R> Visitor<'de> for Text<F> {
        type Value = R;
        fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.write_str("a string")
        }
        fn visit_str<E: Error>(self, s: &str) -> Result<R, E> {
            Ok((self.0)(s))
        }
    }
    d.deserialize_str(Text(f))
}

/// The fields of a node, as serde asks for an enum: the variant's name, then what it holds.
struct Named<M> {
    kind: Word,
    fields: M,
}

impl<'de, M: MapAccess<'de>> Deserializer<'de> for Named<M> {
    type Error = M::Error;

    fn deserialize_any<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, M::Error> {
        visitor.visit_enum(self)
    }

    serde::forward_to_deserialize_any! {
        bool i8 i16 i32 i64 i128 u8 u16 u32 u64 u128 f32 f64 char str string bytes byte_buf option unit unit_struct
        newtype_struct seq tuple tuple_struct map struct enum identifier ignored_any
    }
}

impl<'de, M: MapAccess<'de>> EnumAccess<'de> for Named<M> {
    type Error = M::Error;
    type Variant = Fields<M>;

    fn variant_seed<S: DeserializeSeed<'de>>(self, seed: S) -> Result<(S::Value, Fields<M>), M::Error> {
        let name = seed.deserialize(self.kind.text().into_deserializer())?;
        Ok((name, Fields(self.fields)))
    }
}

struct Fields<M>(M);

impl<'de, M: MapAccess<'de>> VariantAccess<'de> for Fields<M> {
    type Error = M::Error;

    fn unit_variant(mut self) -> Result<(), M::Error> {
        while self.0.next_entry::<IgnoredAny, IgnoredAny>()?.is_some() {}
        Ok(())
    }

    fn newtype_variant_seed<S: DeserializeSeed<'de>>(self, seed: S) -> Result<S::Value, M::Error> {
        seed.deserialize(MapAccessDeserializer::new(self.0))
    }

    fn tuple_variant<V: Visitor<'de>>(self, _: usize, _: V) -> Result<V::Value, M::Error> {
        Err(M::Error::custom("a node with fields that have no names"))
    }

    fn struct_variant<V: Visitor<'de>>(self, _: &'static [&'static str], visitor: V) -> Result<V::Value, M::Error> {
        visitor.visit_map(self.0)
    }
}

/// A value whose form tells what it is: `object` reads it when it is an object, `text` when it is a string, `list`
/// when it is an array.
pub(super) trait ByForm<'de>: Sized {
    const EXPECTING: &'static str;
    fn object<M: MapAccess<'de>>(_: M) -> Result<Self, M::Error> {
        Err(M::Error::custom(format_args!(
            "an object where {} is written",
            Self::EXPECTING
        )))
    }
    fn text<E: Error>(_: &str) -> Result<Self, E> {
        Err(E::custom(format_args!("a string where {} is written", Self::EXPECTING)))
    }
    fn list<A: SeqAccess<'de>>(_: SeqAccessDeserializer<A>) -> Result<Self, A::Error> {
        Err(A::Error::custom(format_args!(
            "a list where {} is written",
            Self::EXPECTING
        )))
    }
}

/// Reads a value whose form tells what it is.
pub(super) fn by_form<'de, T: ByForm<'de>, D: Deserializer<'de>>(d: D) -> Result<T, D::Error> {
    struct Form<T>(PhantomData<T>);
    impl<'de, T: ByForm<'de>> Visitor<'de> for Form<T> {
        type Value = T;
        fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.write_str(T::EXPECTING)
        }
        fn visit_map<M: MapAccess<'de>>(self, map: M) -> Result<T, M::Error> {
            T::object(map)
        }
        fn visit_str<E: Error>(self, s: &str) -> Result<T, E> {
            T::text(s)
        }
        fn visit_seq<A: SeqAccess<'de>>(self, list: A) -> Result<T, A::Error> {
            T::list(SeqAccessDeserializer::new(list))
        }
    }
    d.deserialize_any(Form(PhantomData))
}

#[cfg(test)]
mod tests {
    use super::super::ir::{E, S};

    fn read(text: &str) -> Result<E, String> {
        serde_json::from_str(text).map_err(|e| e.to_string())
    }

    #[test]
    fn a_node_is_read_with_its_kind_first_or_last() {
        for text in [
            r#"{"k":"un","op":"!","a":{"k":"undef"}}"#,
            r#"{"op":"!","a":{"k":"undef"},"k":"un"}"#,
        ] {
            let Ok(E::Un { op, a }) = read(text) else {
                panic!("{text}")
            };
            assert_eq!(&*op, "!");
            assert!(matches!(*a, E::Undef));
        }
    }

    #[test]
    fn a_field_a_node_does_not_have_is_passed_over() {
        assert!(matches!(read(r#"{"k":"undef","later":[1,{"k":"x"}]}"#), Ok(E::Undef)));
        assert!(matches!(read(r#"{"k":"ns","later":1,"id":"a"}"#), Ok(E::Ns { .. })));
    }

    #[test]
    fn a_node_that_is_not_one_is_refused() {
        for (text, why) in [
            ("{}", "missing field `k`"),
            (r#"{"op":"!"}"#, "missing field `k`"),
            (r#"{"k":"nothing"}"#, "unknown variant `nothing`"),
            (r#"{"k":"un","op":"!"}"#, "missing field `a`"),
            ("3", "a node of the program"),
        ] {
            let refused = read(text).err().unwrap_or_default();
            assert!(refused.contains(why), "{text}: {refused}");
        }
        assert!(serde_json::from_str::<S>(r#"{"k":"un"}"#).is_err());
    }
}
