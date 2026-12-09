//! Function parameters and bodies read from the program file when their function is first used.
//!
//! A program is mostly functions no page calls (a framework carries all of its server rendering and most of its
//! helpers), and a body made ready is several times the size of its text. So a declaration read from the program
//! file keeps, for each function body in it, only where in the file the body is; the statements are read when the
//! function is first called, and its scope is laid out then.
//!
//! The place is put into the declaration's text before it is parsed: a function's parameters `[...]` and body
//! `[...]` become `{"at":<offset in the file>,"len":<bytes>}`. A program that was not read from a file has no such places, and
//! its bodies are read as they are.

use super::sealed::Shared;
use serde::Deserialize;
use std::cell::{OnceCell, RefCell};
use std::rc::Rc;

use super::value::Layout;

/// A body shorter than this (in JSON text) is read with its function: the place would take as much room.
const MIN_LAZY: usize = 12;

/// What lays a function out when it is used: the scopes around it, outermost first, and the places of the
/// program's globals.
pub struct Context {
    pub stack: Vec<Shared<Layout>>,
    pub index: Rc<super::image::Places>,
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
pub fn parse_at<T: serde::de::DeserializeOwned>(file: &Rc<std::fs::File>, at: u64, text: &[u8]) -> Result<T, String> {
    let text = split_bodies(text, at);
    let outer = FILE.with(|f| f.borrow_mut().replace(file.clone()));
    let parsed = serde_json::from_slice(&text).map_err(|e| e.to_string());
    FILE.with(|f| *f.borrow_mut() = outer);
    parsed
}

/// `text` with the parameters and the body of each function replaced by their place in the file; `at` is where
/// `text` begins there.
///
/// A function is an object with a `params` array, and its body the array under `body` after it (the compiler
/// writes them in that order; a function written otherwise is read with the declaration).
fn split_bodies(text: &[u8], at: u64) -> Vec<u8> {
    use std::io::Write;
    let mut out: Vec<u8> = Vec::with_capacity(text.len());
    let mut copied = 0;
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
                }
            }
            b'[' if key == b"params" => {
                let lazy = matching_end(text, i).and_then(|params_end| {
                    let (body, body_end) = body_after(text, params_end)?;
                    (body_end - body >= MIN_LAZY).then_some((params_end, body, body_end))
                });
                match lazy {
                    Some((params_end, body, body_end)) => {
                        out.extend_from_slice(&text[copied..i]);
                        let _ = write!(out, "{{\"at\":{},\"len\":{}}}", at + i as u64, params_end - i);
                        out.extend_from_slice(&text[params_end..body]);
                        let _ = write!(out, "{{\"at\":{},\"len\":{}}}", at + body as u64, body_end - body);
                        copied = body_end;
                        i = body_end;
                        key = b"";
                    }
                    None => i += 1,
                }
            }
            _ => i += 1,
        }
    }
    out.extend_from_slice(&text[copied..]);
    out
}

/// The `body` array that follows, in the same object, the value that ended at `from`: where it begins and ends.
fn body_after(text: &[u8], from: usize) -> Option<(usize, usize)> {
    let mut i = from;
    loop {
        while matches!(text.get(i)?, b',' | b' ' | b'\n' | b'\r' | b'\t') {
            i += 1;
        }
        if text[i] != b'"' {
            return None;
        }
        let start = i + 1;
        i = start;
        while *text.get(i)? != b'"' {
            i += if text[i] == b'\\' { 2 } else { 1 };
        }
        let key = &text[start..i];
        i += 1;
        if *text.get(i)? != b':' {
            return None;
        }
        i += 1;
        let value = i;
        match *text.get(value)? {
            b'[' | b'{' => i = matching_end(text, value)?,
            b'"' => {
                i = value + 1;
                while *text.get(i)? != b'"' {
                    i += if text[i] == b'\\' { 2 } else { 1 };
                }
                i += 1;
            }
            _ => {
                while !matches!(text.get(i)?, b',' | b'}') {
                    i += 1;
                }
            }
        }
        if key == b"body" {
            return (text[value] == b'[').then_some((value, i));
        }
    }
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

/// Part of a function (its parameters or its body): where it is in the program file until it is first needed, then
/// what it holds.
pub struct Lazy<T> {
    /// The program file, where in it, how long, and which program file it is ([`super::ir::Src::set`]).
    place: Option<(Rc<std::fs::File>, u64, u32, u16)>,
    parsed: OnceCell<T>,
}

impl<T: serde::de::DeserializeOwned + Default> Lazy<T> {
    /// What the part holds, read from the file the first time.
    pub fn get(&self) -> &T {
        self.parsed.get_or_init(|| match &self.place {
            Some((file, at, len, set)) => super::ir::in_set(*set, || {
                read_at(file, *at, *len as usize).and_then(|text| parse_at(file, *at, &text))
            })
            // The program file was read whole when the program was loaded: a part that no longer reads is a
            // file changed under the process.
            .unwrap_or_else(|e| panic!("a function of the program: {e}")),
            None => T::default(),
        })
    }
}

impl<T: serde::de::DeserializeOwned + Default> Lazy<T> {
    /// Runs `f` on what the part holds. A part not read yet is read for the call and dropped after it, so looking
    /// at a function that never runs does not keep its statements in memory.
    pub fn with<R>(&self, f: impl FnOnce(&T) -> R) -> R {
        if let Some(done) = self.parsed.get() {
            return f(done);
        }
        match &self.place {
            Some((file, at, len, set)) => {
                let fresh: T = super::ir::in_set(*set, || {
                    read_at(file, *at, *len as usize).and_then(|text| parse_at(file, *at, &text))
                })
                .unwrap_or_else(|e| panic!("a function of the program: {e}"));
                f(&fresh)
            }
            None => f(self.get()),
        }
    }
}

impl<'de, T: serde::de::DeserializeOwned> Deserialize<'de> for Lazy<T> {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Text<T> {
            Place { at: u64, len: usize },
            Read(T),
        }
        Ok(match Text::<T>::deserialize(d)? {
            Text::Place { at, len } => {
                let file = FILE
                    .with(|f| f.borrow().clone())
                    .ok_or_else(|| serde::de::Error::custom("a function's place without a program file"))?;
                Lazy {
                    place: Some((file, at, len as u32, super::ir::source_set())),
                    parsed: OnceCell::new(),
                }
            }
            Text::Read(value) => Lazy {
                place: None,
                parsed: OnceCell::from(value),
            },
        })
    }
}
