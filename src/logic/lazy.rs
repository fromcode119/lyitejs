//! Function bodies read from the program file when their function is first used.
//!
//! A program is mostly functions no page calls (a framework carries all of its server rendering and most of its
//! helpers), and a body made ready is several times the size of its text. So a declaration read from the program
//! file keeps, for each function body in it, only where in the file the body is; the statements are read when the
//! function is first called, and its scope is laid out then.
//!
//! The place is put into the declaration's text before it is parsed: a body `[...]` of some size becomes
//! `{"at":<offset in the file>,"len":<bytes>}`. A program that was not read from a file has no such places, and
//! its bodies are read as they are.

use serde::Deserialize;
use std::cell::{Cell, OnceCell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

use super::ir::S;
use super::value::Layout;

/// A body shorter than this (in JSON text) is read with its function: the place would take as much room.
const MIN_LAZY: usize = 64;

/// What lays a function out when it is used: the scopes around it, outermost first, and the places of the
/// program's globals.
pub struct Context {
    pub stack: Vec<Rc<Layout>>,
    pub index: Rc<HashMap<String, usize>>,
}

thread_local! {
    /// The program file the text being parsed was read from.
    static FILE: RefCell<Option<Rc<std::fs::File>>> = const { RefCell::new(None) };
}

/// Reads `len` bytes of the program file from `at`.
pub fn read_at(file: &Rc<std::fs::File>, at: u64, len: usize) -> Result<Vec<u8>, String> {
    let mut text = vec![0u8; len];
    #[cfg(unix)]
    let read = std::os::unix::fs::FileExt::read_exact_at(&**file, &mut text, at);
    #[cfg(not(unix))]
    let read = {
        use std::io::{Read, Seek, SeekFrom};
        let mut f: &std::fs::File = file;
        f.seek(SeekFrom::Start(at)).and_then(|_| f.read_exact(&mut text))
    };
    read.map_err(|e| format!("reading from the program file: {e}"))?;
    Ok(text)
}

/// Parses a piece of the program file that was read from `at`; the function bodies in it stay in the file.
pub fn parse_at<T: serde::de::DeserializeOwned>(
    file: &Rc<std::fs::File>,
    at: u64,
    text: &[u8],
) -> Result<T, String> {
    let text = split_bodies(text, at);
    let outer = FILE.with(|f| f.borrow_mut().replace(file.clone()));
    let parsed = serde_json::from_slice(&text).map_err(|e| e.to_string());
    FILE.with(|f| *f.borrow_mut() = outer);
    parsed
}

/// `text` with each function's body replaced by its place in the file; `at` is where `text` begins there.
///
/// A function is an object with a `params` key, and its body the array under `body` after it (the compiler writes
/// them in that order; a function written otherwise keeps its body).
fn split_bodies(text: &[u8], at: u64) -> Vec<u8> {
    use std::io::Write;
    struct Frame {
        params: bool,
    }
    let mut out: Vec<u8> = Vec::with_capacity(text.len());
    let mut copied = 0;
    let mut stack: Vec<Frame> = Vec::new();
    let mut key: &[u8] = b"";
    let mut i = 0;
    while i < text.len() {
        match text[i] {
            b'"' => {
                let start = i + 1;
                i = start;
                while i < text.len() && text[i] != b'"' {
                    i += if text[i] == b'\\' { 2 } else { 1 };
                }
                let content = &text[start..i.min(text.len())];
                i += 1;
                if text.get(i) == Some(&b':') {
                    key = content;
                    if key == b"params" {
                        if let Some(f) = stack.last_mut() {
                            f.params = true;
                        }
                    }
                }
            }
            b'{' => {
                stack.push(Frame { params: false });
                key = b"";
                i += 1;
            }
            b'[' => {
                let in_fn = stack.last().is_some_and(|f| f.params) && key == b"body";
                let end = if in_fn { matching_end(text, i) } else { None };
                match end {
                    Some(end) if end - i >= MIN_LAZY => {
                        out.extend_from_slice(&text[copied..i]);
                        let _ = write!(out, "{{\"at\":{},\"len\":{}}}", at + i as u64, end - i);
                        copied = end;
                        i = end;
                    }
                    _ => {
                        stack.push(Frame { params: false });
                        key = b"";
                        i += 1;
                    }
                }
            }
            b'}' | b']' => {
                stack.pop();
                i += 1;
            }
            _ => i += 1,
        }
    }
    out.extend_from_slice(&text[copied..]);
    out
}

/// Where the array or object that begins at `start` ends (one past its closing bracket).
fn matching_end(text: &[u8], start: usize) -> Option<usize> {
    let mut depth = 0usize;
    let mut i = start;
    while i < text.len() {
        match text[i] {
            b'"' => {
                i += 1;
                while i < text.len() && text[i] != b'"' {
                    i += if text[i] == b'\\' { 2 } else { 1 };
                }
            }
            b'[' | b'{' => depth += 1,
            b']' | b'}' => {
                depth -= 1;
                if depth == 0 {
                    return Some(i + 1);
                }
            }
            _ => {}
        }
        i += 1;
    }
    None
}

/// A function's body: where it is in the program file until it is first needed, then the statements.
pub struct LazyBody {
    place: Option<(Rc<std::fs::File>, u64, usize)>,
    parsed: OnceCell<Box<[S]>>,
    pub(super) laid_out: Cell<bool>,
    pub(super) context: Cell<Option<Rc<Context>>>,
}

impl LazyBody {
    /// The statements, read from the file the first time.
    pub fn get(&self) -> &[S] {
        self.parsed.get_or_init(|| match &self.place {
            Some((file, at, len)) => read_at(file, *at, *len)
                .and_then(|text| parse_at(file, *at, &text))
                // The program file was read whole when the program was loaded: a body that no longer reads is a
                // file changed under the process.
                .unwrap_or_else(|e| panic!("a function of the program: {e}")),
            None => Box::default(),
        })
    }
}

impl<'de> Deserialize<'de> for LazyBody {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Text {
            Place { at: u64, len: usize },
            Statements(Box<[S]>),
        }
        let (place, parsed) = match Text::deserialize(d)? {
            Text::Place { at, len } => {
                let file = FILE
                    .with(|f| f.borrow().clone())
                    .ok_or_else(|| serde::de::Error::custom("a function body's place without a program file"))?;
                (Some((file, at, len)), OnceCell::new())
            }
            Text::Statements(body) => (None, OnceCell::from(body)),
        };
        Ok(LazyBody {
            place,
            parsed,
            laid_out: Cell::new(false),
            context: Cell::new(None),
        })
    }
}
