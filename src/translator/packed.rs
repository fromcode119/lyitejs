//! A finished piece of the program, kept as its JSON text.
//!
//! A tree of `Value`s costs ten times its text in memory, and a program is held whole until it is written, so each
//! piece is written as text as soon as it is made. While a program is being built (`Spill::begin`) that text goes to
//! a file beside the output and only its place is kept: the program is then read back one piece at a time as it is
//! written, and what is in memory is the translator's own tables, not the output.

use serde_json::Value;
use std::fs::File;
use std::os::unix::fs::FileExt;
use std::path::Path;
use std::sync::Mutex;

/// Where pieces go while a program is built, and what has not reached the file yet.
struct Spill {
    file: File,
    /// The file's length and what follows it, not yet written.
    written: u64,
    pending: Vec<u8>,
}

const FLUSH_AT: usize = 1 << 17;

static SPILL: Mutex<Option<Spill>> = Mutex::new(None);

enum Place {
    Memory(Box<str>),
    File { at: u64, len: u32 },
}

pub struct Packed {
    place: Place,
    empty_list: bool,
}

impl Packed {
    pub fn new(v: &Value) -> Packed {
        let text = serde_json::to_string(v).unwrap_or_default();
        let empty_list = text == "[]";
        let mut spill = SPILL.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(s) = spill.as_mut() {
            if let Ok(len) = u32::try_from(text.len()) {
                let at = s.written + s.pending.len() as u64;
                s.pending.extend_from_slice(text.as_bytes());
                if s.pending.len() >= FLUSH_AT && s.flush().is_err() {
                    // Without its file the piece stays in memory, and so does every one after it.
                    return Packed {
                        place: Place::Memory(text.into_boxed_str()),
                        empty_list,
                    };
                }
                return Packed {
                    place: Place::File { at, len },
                    empty_list,
                };
            }
        }
        Packed {
            place: Place::Memory(text.into_boxed_str()),
            empty_list,
        }
    }

    /// The value it was made from (numbers keep their kind: a float prints with its point and reads back as one).
    pub fn value(&self) -> Value {
        match &self.place {
            Place::Memory(text) => serde_json::from_str(text).unwrap_or(Value::Null),
            Place::File { at, len } => {
                let mut spill = SPILL.lock().unwrap_or_else(|e| e.into_inner());
                let Some(s) = spill.as_mut() else { return Value::Null };
                if s.flush().is_err() {
                    return Value::Null;
                }
                let mut bytes = vec![0u8; *len as usize];
                if s.file.read_exact_at(&mut bytes, *at).is_err() {
                    return Value::Null;
                }
                serde_json::from_slice(&bytes).unwrap_or(Value::Null)
            }
        }
    }

    /// Whether it is `[]`.
    pub fn is_empty_list(&self) -> bool {
        self.empty_list
    }
}

impl Spill {
    fn flush(&mut self) -> std::io::Result<()> {
        if self.pending.is_empty() {
            return Ok(());
        }
        self.file.write_all_at(&self.pending, self.written)?;
        self.written += self.pending.len() as u64;
        self.pending.clear();
        Ok(())
    }
}

/// Pieces made between `begin` and the guard's drop are kept in a file at `path` that is unlinked at once: it is
/// gone when the process ends, however it ends.
pub struct SpillGuard;

impl SpillGuard {
    /// A program that cannot open its file keeps its pieces in memory, as before.
    pub fn begin(path: &Path) -> SpillGuard {
        if let Ok(file) = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(true)
            .open(path)
        {
            let _ = std::fs::remove_file(path);
            *SPILL.lock().unwrap_or_else(|e| e.into_inner()) = Some(Spill {
                file,
                written: 0,
                pending: Vec::new(),
            });
        }
        SpillGuard
    }
}

impl Drop for SpillGuard {
    fn drop(&mut self) {
        SPILL.lock().unwrap_or_else(|e| e.into_inner()).take();
    }
}
