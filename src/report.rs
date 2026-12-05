//! What one render used: the templates it went through and the paths it read from tracked data.
//! A host uses it to send the browser only what the page needs (the translations it printed, the
//! packages whose templates it rendered).

use minijinja::value::{Enumerator, Object, ObjectRepr, Value};
use std::cell::RefCell;
use std::collections::BTreeSet;
use std::sync::{Arc, Mutex};

/// The function every loaded template calls first, so a render knows which templates it went through.
pub const USED_FUNCTION: &str = "__template_used";

thread_local! {
    static USED: RefCell<Option<BTreeSet<String>>> = const { RefCell::new(None) };
}

/// Records `name` for the render running on this thread; prints nothing.
pub fn record_used(name: String) -> Value {
    USED.with(|used| {
        if let Some(set) = used.borrow_mut().as_mut() {
            set.insert(name);
        }
    });
    Value::from_safe_string(String::new())
}

/// Collects the templates used by `run` on this thread.
pub fn collect_used<T>(run: impl FnOnce() -> T) -> (T, BTreeSet<String>) {
    USED.with(|used| *used.borrow_mut() = Some(BTreeSet::new()));
    let result = run();
    let names = USED.with(|used| used.borrow_mut().take().unwrap_or_default());
    (result, names)
}

/// The source a template is stored with: its own, after a call recording that it was used. A template
/// that extends another is left as it is, since anything before `extends` would be printed.
pub fn with_marker(name: &str, source: String) -> String {
    if source.contains("{% extends") || source.contains("{%- extends") {
        return source;
    }
    let quoted = serde_json::to_string(name).unwrap_or_else(|_| "\"\"".into());
    format!("{{{{ {USED_FUNCTION}({quoted}) }}}}{source}")
}

/// A JSON object handed to templates that remembers every leaf path a template read (`nav.home.title`),
/// and every object it walked through as a whole (a loop over its keys).
#[derive(Debug)]
pub struct Tracked {
    root: Arc<serde_json::Value>,
    pointer: String,
    path: String,
    reads: Arc<Mutex<BTreeSet<String>>>,
}

impl Tracked {
    pub fn new(root: Arc<serde_json::Value>, reads: Arc<Mutex<BTreeSet<String>>>) -> Self {
        Tracked {
            root,
            pointer: String::new(),
            path: String::new(),
            reads,
        }
    }

    fn node(&self) -> Option<&serde_json::Value> {
        self.root.pointer(&self.pointer)
    }

    fn record(&self, path: &str) {
        if let Ok(mut reads) = self.reads.lock() {
            reads.insert(path.to_string());
        }
    }
}

impl Object for Tracked {
    fn repr(self: &Arc<Self>) -> ObjectRepr {
        ObjectRepr::Map
    }

    fn get_value(self: &Arc<Self>, key: &Value) -> Option<Value> {
        let key = key.as_str()?;
        let child = self.node()?.get(key)?;
        let path = if self.path.is_empty() {
            key.to_string()
        } else {
            format!("{}.{key}", self.path)
        };
        if child.is_object() {
            let pointer = format!("{}/{}", self.pointer, key.replace('~', "~0").replace('/', "~1"));
            return Some(Value::from_object(Tracked {
                root: self.root.clone(),
                pointer,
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
        match self.node().and_then(|node| node.as_object()) {
            Some(map) => Enumerator::Values(map.keys().map(|key| Value::from(key.as_str())).collect()),
            None => Enumerator::Empty,
        }
    }
}
