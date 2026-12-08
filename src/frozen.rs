//! JSON a server keeps between renders, small.
//!
//! A value the host stores once and names in many renders (a site's dictionary of words, its configuration) is
//! read, never changed. `serde_json::Value` is several times the size of the text it was read from: every object
//! is a table with its keys as strings of their own. [`Frozen`] keeps the same JSON as one list per object, with
//! each key and each short string shared with every other place that has the same text (the same key in the
//! next version of the same dictionary is the same memory), and templates read it where it is, through a
//! [`View`], without making a copy of it for the render.

use minijinja::value::{Enumerator, Object, ObjectRepr, Value};
use serde::de::{Deserialize, Deserializer, MapAccess, SeqAccess, Visitor};
use serde::ser::{Serialize, SerializeMap, SerializeSeq, Serializer};
use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::{Arc, Mutex};

/// Strings longer than this are kept as they are: they are rarely the same text twice.
const SHARE_UP_TO: usize = 1024;
/// An object with more keys than this keeps its keys in order too, so a key is found by halving.
const LINEAR_UP_TO: usize = 12;
/// At most this many strings are shared; past it a string is kept on its own, so the pool cannot grow without end.
const POOL_UP_TO: usize = 1 << 20;

static POOL: Mutex<Option<HashSet<Arc<str>>>> = Mutex::new(None);

fn share(text: &str) -> Arc<str> {
    if text.len() > SHARE_UP_TO {
        return Arc::from(text);
    }
    let mut guard = POOL.lock().unwrap_or_else(|e| e.into_inner());
    let pool = guard.get_or_insert_with(HashSet::new);
    match pool.get(text) {
        Some(found) => found.clone(),
        None => {
            let made: Arc<str> = Arc::from(text);
            if pool.len() < POOL_UP_TO {
                pool.insert(made.clone());
            }
            made
        }
    }
}

/// Lets go of the shared strings no value holds any more.
pub fn forget_unused() {
    let mut guard = POOL.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(pool) = guard.as_mut() {
        pool.retain(|text| Arc::strong_count(text) > 1);
        pool.shrink_to_fit();
    }
}

#[derive(Debug)]
pub enum Node {
    Null,
    Bool(bool),
    Num(serde_json::Number),
    Str(Arc<str>),
    Arr(Box<[Node]>),
    Obj(Box<Table>),
}

/// An object's keys and values in the order they were written, with their order by key for a large one.
#[derive(Debug)]
pub struct Table {
    entries: Box<[(Arc<str>, Node)]>,
    by_key: Box<[u32]>,
}

impl Table {
    fn new(entries: Vec<(Arc<str>, Node)>) -> Table {
        let n = entries.len();
        let mut by_key: Vec<u32> = if n > LINEAR_UP_TO {
            (0..n as u32).collect()
        } else {
            Vec::new()
        };
        let duplicate = if n > LINEAR_UP_TO {
            by_key.sort_by(|&a, &b| entries[a as usize].0.cmp(&entries[b as usize].0).then(a.cmp(&b)));
            by_key
                .windows(2)
                .any(|w| entries[w[0] as usize].0 == entries[w[1] as usize].0)
        } else {
            (1..n).any(|i| entries[..i].iter().any(|(k, _)| *k == entries[i].0))
        };
        if duplicate {
            // The last of a key's values stays where its first was, as in `serde_json::Map`.
            let mut at: HashMap<Arc<str>, usize> = HashMap::new();
            let mut kept: Vec<(Arc<str>, Node)> = Vec::new();
            for (key, value) in entries {
                match at.get(&key) {
                    Some(&i) => kept[i].1 = value,
                    None => {
                        at.insert(key.clone(), kept.len());
                        kept.push((key, value));
                    }
                }
            }
            return Table::new(kept);
        }
        Table {
            entries: entries.into_boxed_slice(),
            by_key: by_key.into_boxed_slice(),
        }
    }

    fn find(&self, key: &str) -> Option<usize> {
        if self.by_key.is_empty() {
            return self.entries.iter().position(|(k, _)| &**k == key);
        }
        self.by_key
            .binary_search_by(|&i| (*self.entries[i as usize].0).cmp(key))
            .ok()
            .map(|at| self.by_key[at] as usize)
    }
}

struct NodeVisitor;

impl<'de> Visitor<'de> for NodeVisitor {
    type Value = Node;
    fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str("any valid JSON value")
    }
    fn visit_unit<E>(self) -> Result<Node, E> {
        Ok(Node::Null)
    }
    fn visit_none<E>(self) -> Result<Node, E> {
        Ok(Node::Null)
    }
    fn visit_bool<E>(self, v: bool) -> Result<Node, E> {
        Ok(Node::Bool(v))
    }
    fn visit_i64<E>(self, v: i64) -> Result<Node, E> {
        Ok(Node::Num(v.into()))
    }
    fn visit_u64<E>(self, v: u64) -> Result<Node, E> {
        Ok(Node::Num(v.into()))
    }
    fn visit_f64<E>(self, v: f64) -> Result<Node, E> {
        Ok(serde_json::Number::from_f64(v).map_or(Node::Null, Node::Num))
    }
    fn visit_str<E>(self, v: &str) -> Result<Node, E> {
        Ok(Node::Str(share(v)))
    }
    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Node, A::Error> {
        let mut items = Vec::with_capacity(seq.size_hint().unwrap_or(0).min(4096));
        while let Some(item) = seq.next_element::<Node>()? {
            items.push(item);
        }
        Ok(Node::Arr(items.into_boxed_slice()))
    }
    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Node, A::Error> {
        let mut entries = Vec::with_capacity(map.size_hint().unwrap_or(0).min(4096));
        while let Some(key) = map.next_key::<std::borrow::Cow<'de, str>>()? {
            entries.push((share(&key), map.next_value::<Node>()?));
        }
        Ok(Node::Obj(Box::new(Table::new(entries))))
    }
}

impl<'de> Deserialize<'de> for Node {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Node, D::Error> {
        d.deserialize_any(NodeVisitor)
    }
}

impl Serialize for Node {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        match self {
            Node::Null => s.serialize_unit(),
            Node::Bool(b) => s.serialize_bool(*b),
            Node::Num(n) => n.serialize(s),
            Node::Str(text) => s.serialize_str(text),
            Node::Arr(items) => {
                let mut seq = s.serialize_seq(Some(items.len()))?;
                for item in items.iter() {
                    seq.serialize_element(item)?;
                }
                seq.end()
            }
            Node::Obj(table) => {
                let mut map = s.serialize_map(Some(table.entries.len()))?;
                for (key, value) in table.entries.iter() {
                    map.serialize_entry(&**key, value)?;
                }
                map.end()
            }
        }
    }
}

/// JSON kept between renders. See the module.
#[derive(Debug)]
pub struct Frozen {
    root: Node,
}

impl Frozen {
    /// Reads JSON text.
    pub fn from_slice(text: &[u8]) -> Result<Frozen, serde_json::Error> {
        match serde_json::from_slice(text) {
            Ok(root) => Ok(Frozen { root }),
            Err(error) => {
                // What the failed read had shared is held by nothing now.
                forget_unused();
                Err(error)
            }
        }
    }

    /// The same JSON as a `serde_json::Value`.
    pub fn from_value(value: &serde_json::Value) -> Frozen {
        // A value that was JSON is JSON again: writing and reading it cannot fail.
        let text = serde_json::to_vec(value).unwrap_or_default();
        Frozen::from_slice(&text).unwrap_or(Frozen { root: Node::Null })
    }

    /// What a template gets: for an object a [`View`] that reads it where it is, otherwise the value itself.
    /// When `reads` is given, the paths a template reads under it are recorded there.
    pub fn value(self: &Arc<Self>, reads: Option<Arc<Mutex<BTreeSet<String>>>>) -> Value {
        match (&self.root, &reads) {
            (Node::Obj(_), _) | (_, Some(_)) => Value::from_object(View {
                root: self.clone(),
                at: Vec::new(),
                path: String::new(),
                reads,
            }),
            _ => Value::from_serialize(&self.root),
        }
    }
}

/// An object of a [`Frozen`] as a template reads it.
#[derive(Debug)]
pub struct View {
    root: Arc<Frozen>,
    /// The place of each step from the root, in its object's order.
    at: Vec<u32>,
    path: String,
    reads: Option<Arc<Mutex<BTreeSet<String>>>>,
}

impl View {
    fn table(&self) -> Option<&Table> {
        let mut node = &self.root.root;
        for &i in &self.at {
            node = match node {
                Node::Obj(table) => &table.entries.get(i as usize)?.1,
                _ => return None,
            };
        }
        match node {
            Node::Obj(table) => Some(table),
            _ => None,
        }
    }

    fn record(&self, path: &str) {
        if let Some(reads) = &self.reads {
            if let Ok(mut reads) = reads.lock() {
                reads.insert(path.to_string());
            }
        }
    }
}

impl Object for View {
    fn repr(self: &Arc<Self>) -> ObjectRepr {
        ObjectRepr::Map
    }

    fn get_value(self: &Arc<Self>, key: &Value) -> Option<Value> {
        let key = key.as_str()?;
        let table = self.table()?;
        let i = table.find(key)?;
        let child = &table.entries[i].1;
        let path = if self.path.is_empty() {
            key.to_string()
        } else {
            format!("{}.{key}", self.path)
        };
        if matches!(child, Node::Obj(_)) {
            let mut at = self.at.clone();
            at.push(i as u32);
            return Some(Value::from_object(View {
                root: self.root.clone(),
                at,
                path,
                reads: self.reads.clone(),
            }));
        }
        self.record(&path);
        Some(Value::from_serialize(child))
    }

    fn enumerate(self: &Arc<Self>) -> Enumerator {
        if !self.path.is_empty() {
            self.record(&self.path);
        }
        match self.table() {
            Some(table) => Enumerator::Values(table.entries.iter().map(|(k, _)| Value::from(&**k)).collect()),
            None => Enumerator::Empty,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_what_serde_json_reads() {
        let text = br#"{"b":1,"a":{"x":[1,2.5,"s",null,true],"y":{}},"b":2,"n":-3,"big":18446744073709551615}"#;
        let frozen = Frozen::from_slice(text).unwrap();
        let wanted: serde_json::Value = serde_json::from_slice(text).unwrap();
        assert_eq!(serde_json::to_value(&frozen.root).unwrap(), wanted);
        assert_eq!(
            serde_json::to_string(&frozen.root).unwrap(),
            serde_json::to_string(&wanted).unwrap()
        );
    }

    #[test]
    fn finds_keys_in_a_large_object_and_keeps_the_last_of_a_repeated_key() {
        let mut text = String::from("{");
        for i in (0..100).rev() {
            text.push_str(&format!("\"k{i}\":{i},"));
        }
        text.push_str("\"k5\":\"again\"}");
        let frozen = Arc::new(Frozen::from_slice(text.as_bytes()).unwrap());
        let wanted: serde_json::Value = serde_json::from_str(&text).unwrap();
        assert_eq!(
            serde_json::to_string(&frozen.root).unwrap(),
            serde_json::to_string(&wanted).unwrap()
        );
        let Node::Obj(table) = &frozen.root else {
            panic!("an object")
        };
        assert!(matches!(&table.entries[table.find("k5").unwrap()].1, Node::Str(s) if &**s == "again"));
        assert!(table.find("k100").is_none());
    }

    #[test]
    fn a_body_that_is_not_json_leaves_nothing_shared() {
        let pooled = |text: &str| POOL.lock().unwrap().as_ref().is_some_and(|pool| pool.contains(text));
        assert!(Frozen::from_slice(br#"{"never-kept-key-1":"never-kept-value-1","x":"#).is_err());
        assert!(!pooled("never-kept-key-1"));
        assert!(!pooled("never-kept-value-1"));
    }

    #[test]
    fn same_text_is_the_same_memory() {
        let a = Frozen::from_slice(br#"{"greeting":"a longer sentence that repeats"}"#).unwrap();
        let b = Frozen::from_slice(br#"{"greeting":"a longer sentence that repeats"}"#).unwrap();
        let (Node::Obj(x), Node::Obj(y)) = (&a.root, &b.root) else {
            panic!("objects")
        };
        assert!(Arc::ptr_eq(&x.entries[0].0, &y.entries[0].0));
        let (Node::Str(x), Node::Str(y)) = (&x.entries[0].1, &y.entries[0].1) else {
            panic!("strings")
        };
        assert!(Arc::ptr_eq(x, y));
    }
}
