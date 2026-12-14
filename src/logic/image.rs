//! The index of a program file: where each declaration, module namespace, `inits` and `effects` list is in the file,
//! found by name, as one block of bytes that is never written once it is made.
//!
//! A program file is read in parts, each the first time it is used (`lazy.rs`); what has to be in memory from the
//! start is where each part is. Kept as maps of strings, that took two megabytes in every process. As this block it
//! is a fraction of that, and written beside the program file (`lyite image`) it is mapped instead of made: every
//! process that renders with the same file (a prelude every site is built against) then reads the same pages of
//! the system's file cache, and none of them holds a copy.
//!
//! The block begins with a header that names the program file it was made from by its length and a hash of its
//! bytes, so an index made for another version of the file is not used: the program is then indexed again, in
//! memory.
//!
//! Layout, every number little-endian:
//!
//! - header: `LYITEIMG`, the format, the source's length and hash, then where the names, the program's other
//!   fields (`meta`, as JSON) and each of the four tables are;
//! - a table: one 24-byte record per entry (`name offset u32`, `name length u32`, `place u64`, `length u32`,
//!   `u32` unused), then a hash table of `u32` slots (entry + 1, 0 for none), a power of two long, probed linearly.

use crate::logic::jstr::Str;
use std::fs::File;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use indexmap::IndexMap;
use serde::{Deserialize, Serialize};
use serde_json::value::RawValue;

use super::mapped::Mapped;

const MAGIC: &[u8; 8] = b"LYITEIMG";
/// Raised whenever the layout changes, so an index of an older layout is made again rather than misread.
const FORMAT: u32 = 2;
const HEADER: usize = 48 + 16 * TABLES;
const TABLES: usize = 4;
const RECORD: usize = 24;

/// The four tables of an index.
#[derive(Clone, Copy)]
pub enum Table {
    Globals = 0,
    Modules = 1,
    Inits = 2,
    Effects = 3,
}

/// The text the index points into: the program file, or a program given as text.
pub enum Source {
    File(Rc<File>),
    Text(Str),
}

impl Source {
    /// The text of the part at `at`, `len` bytes long, as it is written.
    pub fn text(&self, at: u64, len: usize) -> Result<Vec<u8>, String> {
        match self {
            Source::File(file) => super::lazy::read_at(file, at, len),
            Source::Text(text) => text
                .as_bytes()
                .get(at as usize..at as usize + len)
                .map(<[u8]>::to_vec)
                .ok_or_else(|| "a place outside the program text".to_string()),
        }
    }

    /// Parses the part of the source at `at`, `len` bytes long. Read from a file, the functions in it stay there
    /// until they are first called (`lazy.rs`).
    pub fn parse<T: serde::de::DeserializeOwned>(&self, at: u64, len: usize) -> Result<T, String> {
        match self {
            Source::File(file) => {
                let text = super::lazy::read_at(file, at, len)?;
                super::lazy::parse_at(file, at, &text)
            }
            Source::Text(text) => {
                let part = text
                    .get(at as usize..at as usize + len)
                    .ok_or_else(|| "a place outside the program text".to_string())?;
                serde_json::from_str(part).map_err(|e| e.to_string())
            }
        }
    }
}

enum Bytes {
    Mapped(Mapped),
    Made(Box<[u8]>),
}

/// The index of one program file. See the module documentation.
pub struct Image {
    bytes: Bytes,
    source: Source,
}

/// The program's fields that are not tables: small, so kept as JSON.
#[derive(Serialize, Deserialize, Default)]
pub struct Meta {
    pub version: u32,
    #[serde(default)]
    pub entries: std::collections::HashMap<String, String>,
    #[serde(default)]
    pub boot: std::collections::HashMap<String, Vec<String>>,
    #[serde(default)]
    pub problems: Vec<String>,
    #[serde(default)]
    pub link: Option<String>,
    #[serde(default, rename = "filesDir")]
    pub files_dir: Option<String>,
    /// Where the program's module texts are (`sources`), read when a function's text is first asked for.
    #[serde(default)]
    pub sources: Option<(u64, u32)>,
}

/// A program file as the index needs it: each part left as its text, to know where it is.
#[derive(Deserialize)]
struct Outline<'a> {
    version: u32,
    #[serde(default)]
    entries: std::collections::HashMap<String, String>,
    #[serde(default)]
    boot: std::collections::HashMap<String, Vec<String>>,
    #[serde(default)]
    problems: Vec<String>,
    #[serde(default)]
    link: Option<String>,
    #[serde(default, rename = "filesDir")]
    files_dir: Option<String>,
    #[serde(borrow, default)]
    globals: IndexMap<String, &'a RawValue>,
    #[serde(borrow, default)]
    modules: IndexMap<String, &'a RawValue>,
    #[serde(borrow, default)]
    inits: IndexMap<String, &'a RawValue>,
    #[serde(borrow, default)]
    effects: IndexMap<String, &'a RawValue>,
    #[serde(borrow, default)]
    sources: Option<&'a RawValue>,
}

/// Where the index of the program file at `path` is written.
pub fn path_of(path: &Path) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(".image");
    PathBuf::from(name)
}

impl Image {
    /// The index of the program file at `path`: the one written beside it when it was made for this file, made
    /// in memory otherwise.
    pub fn open(path: &Path) -> Result<Image, String> {
        let err = |e: std::io::Error| format!("{}: {e}", path.display());
        let file = File::open(path).map_err(err)?;
        let text = Mapped::of(&file).map_err(err)?;
        let (len, hash) = (text.bytes().len() as u64, fingerprint(text.bytes()));
        let index = path_of(path);
        let found = File::open(&index).ok().filter(|f| match trusted(&index, f, &file) {
            Ok(()) => true,
            Err(why) => {
                warn_once(&format!(
                    "{}: not used, {why}; the index is made in memory",
                    index.display()
                ));
                false
            }
        });
        if let Some(bytes) = found.and_then(|f| Mapped::of(&f).ok()) {
            if matches(bytes.bytes(), len, hash) {
                return Ok(Image {
                    bytes: Bytes::Mapped(bytes),
                    source: Source::File(Rc::new(file)),
                });
            }
        }
        let made = make(text.bytes()).map_err(|e| format!("{}: {e}", path.display()))?;
        Ok(Image {
            bytes: Bytes::Made(made.into_boxed_slice()),
            source: Source::File(Rc::new(file)),
        })
    }

    /// The index of a program given as text.
    pub fn of_text(text: &str) -> Result<Image, String> {
        Ok(Image {
            bytes: Bytes::Made(make(text.as_bytes())?.into_boxed_slice()),
            source: Source::Text(Str::from(text)),
        })
    }

    /// Writes the index of the program file at `path` beside it, unless the one there is already its index.
    /// Returns where it is and whether it was written.
    pub fn write(path: &Path) -> Result<(PathBuf, bool), String> {
        let err = |e: std::io::Error| format!("{}: {e}", path.display());
        let text = Mapped::of(&File::open(path).map_err(err)?).map_err(err)?;
        let out = path_of(path);
        let (len, hash) = (text.bytes().len() as u64, fingerprint(text.bytes()));
        if std::fs::read(&out).is_ok_and(|b| matches(&b, len, hash)) {
            return Ok((out, false));
        }
        let made = make(text.bytes()).map_err(|e| format!("{}: {e}", path.display()))?;
        let werr = |e: std::io::Error| format!("{}: {e}", out.display());
        let dir = out
            .parent()
            .filter(|d| !d.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        only_ours(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        // Written whole under another name first, so a process never maps half an index. The name is new and
        // unguessable, and the file is made, never opened: a link planted under it is not followed.
        let mut partial = out.as_os_str().to_owned();
        partial.push(format!(".{:016x}.partial", random().map_err(werr)?));
        let partial = PathBuf::from(partial);
        let written = (|| {
            let mut options = std::fs::OpenOptions::new();
            options.write(true).create_new(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                options.custom_flags(O_NOFOLLOW).mode(0o644);
            }
            let mut file = options.open(&partial)?;
            std::io::Write::write_all(&mut file, &made)?;
            file.sync_all()?;
            std::fs::rename(&partial, &out)
        })();
        if let Err(e) = written {
            // Only a file this call made is removed: one that was already there made `open` fail first.
            if !matches!(e.kind(), std::io::ErrorKind::AlreadyExists) {
                let _ = std::fs::remove_file(&partial);
            }
            return Err(werr(e));
        }
        Ok((out, true))
    }

    fn bytes(&self) -> &[u8] {
        match &self.bytes {
            Bytes::Mapped(m) => m.bytes(),
            Bytes::Made(b) => b,
        }
    }

    pub fn source(&self) -> &Source {
        &self.source
    }

    pub fn meta(&self) -> Result<Meta, String> {
        let b = self.bytes();
        let (at, len) = (u32_at(b, 32) as usize, u32_at(b, 36) as usize);
        serde_json::from_slice(&b[at..at + len]).map_err(|e| e.to_string())
    }

    /// How many entries `table` has.
    pub fn len(&self, table: Table) -> usize {
        u32_at(self.bytes(), 48 + 16 * table as usize + 4) as usize
    }

    /// The name of entry `i` of `table`.
    pub fn name(&self, table: Table, i: usize) -> &str {
        let b = self.bytes();
        let r = u32_at(b, 48 + 16 * table as usize) as usize + i * RECORD;
        let (at, len) = (
            u32_at(b, 40) as usize + u32_at(b, r) as usize,
            u32_at(b, r + 4) as usize,
        );
        // Checked to be UTF-8 when the index was opened or made.
        std::str::from_utf8(&b[at..at + len]).unwrap_or("")
    }

    /// Where entry `i` of `table` is in the source, and how long it is.
    pub fn place(&self, table: Table, i: usize) -> (u64, usize) {
        let b = self.bytes();
        let r = u32_at(b, 48 + 16 * table as usize) as usize + i * RECORD;
        (u64_at(b, r + 8), u32_at(b, r + 16) as usize)
    }

    /// The entry of `table` named `name`.
    pub fn find(&self, table: Table, name: &str) -> Option<usize> {
        let b = self.bytes();
        let t = 48 + 16 * table as usize;
        let (slots, cap) = (u32_at(b, t + 8) as usize, u32_at(b, t + 12) as usize);
        if cap == 0 {
            return None;
        }
        let mut i = name_hash(name) as usize & (cap - 1);
        loop {
            match u32_at(b, slots + 4 * i) {
                0 => return None,
                s if self.name(table, s as usize - 1) == name => return Some(s as usize - 1),
                _ => i = (i + 1) & (cap - 1),
            }
        }
    }
}

#[cfg(all(target_os = "linux", any(target_arch = "aarch64", target_arch = "arm")))]
const O_NOFOLLOW: i32 = 0o100000;
#[cfg(all(target_os = "linux", not(any(target_arch = "aarch64", target_arch = "arm"))))]
const O_NOFOLLOW: i32 = 0o400000;
#[cfg(all(unix, not(target_os = "linux")))]
const O_NOFOLLOW: i32 = 0x100;

/// Refuses to write into a directory another user can write into: there a file could be planted or swapped under
/// the name an index is written to. It must belong to this process's user and be writable by no one else.
fn only_ours(dir: &Path) -> Result<(), String> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        extern "C" {
            fn geteuid() -> u32;
        }
        let meta = std::fs::metadata(dir).map_err(|e| e.to_string())?;
        // SAFETY: `geteuid` only reads the process's effective user id.
        let me = unsafe { geteuid() };
        if meta.uid() != me {
            return Err(format!(
                "the directory belongs to user {}, not to this process's user {me}",
                meta.uid()
            ));
        }
        if meta.mode() & 0o022 != 0 {
            return Err(format!(
                "other users can write into the directory (mode {:o}): no index is written there",
                meta.mode() & 0o777
            ));
        }
    }
    #[cfg(not(unix))]
    let _ = dir;
    Ok(())
}

/// Whether the index file `index`, open as `file`, can be trusted as the index of the program open as `program`:
/// neither it nor its directory can be written by a group or by other users, and it belongs to the user the
/// program file belongs to, or to this process's user. Anyone else could otherwise point a process into a text it
/// does not hold.
fn trusted(index: &Path, file: &File, program: &File) -> Result<(), String> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        extern "C" {
            fn geteuid() -> u32;
        }
        let dir = index
            .parent()
            .filter(|d| !d.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        let dir_meta = std::fs::metadata(dir).map_err(|e| e.to_string())?;
        if dir_meta.mode() & 0o022 != 0 {
            return Err(format!(
                "a group or other users can write into its directory (mode {:o})",
                dir_meta.mode() & 0o777
            ));
        }
        let meta = file.metadata().map_err(|e| e.to_string())?;
        if meta.mode() & 0o022 != 0 {
            return Err(format!(
                "a group or other users can write it (mode {:o})",
                meta.mode() & 0o777
            ));
        }
        let owner = program.metadata().map_err(|e| e.to_string())?.uid();
        // SAFETY: `geteuid` only reads the process's effective user id.
        let me = unsafe { geteuid() };
        if meta.uid() != owner && meta.uid() != me {
            return Err(format!(
                "it belongs to user {}, neither the program file's owner nor this process's user",
                meta.uid()
            ));
        }
    }
    #[cfg(not(unix))]
    let _ = (index, file, program);
    Ok(())
}

/// Says once per process, on standard error, why an index file was passed over.
fn warn_once(message: &str) {
    static SAID: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    if !SAID.swap(true, std::sync::atomic::Ordering::Relaxed) {
        eprintln!("lyite: {message}");
    }
}

/// Eight random bytes from the system, for a name no one can guess in advance.
fn random() -> std::io::Result<u64> {
    let mut bytes = [0u8; 8];
    std::io::Read::read_exact(&mut File::open("/dev/urandom")?, &mut bytes)?;
    Ok(u64::from_le_bytes(bytes))
}

/// Whether `bytes` is an index of this format for a source of `len` bytes hashing to `hash`, whole.
fn matches(bytes: &[u8], len: u64, hash: u64) -> bool {
    bytes.len() >= HEADER
        && &bytes[..8] == MAGIC
        && u32_at(bytes, 8) == FORMAT
        && u64_at(bytes, 16) == len
        && u64_at(bytes, 24) == hash
        && valid(bytes)
}

/// Every place the header and the records give lies inside `bytes`, and every name is UTF-8: a truncated or
/// damaged file is not read past its end.
fn valid(b: &[u8]) -> bool {
    let n = b.len();
    let within = |at: usize, len: usize| at.checked_add(len).is_some_and(|end| end <= n);
    let (names, names_len) = (u32_at(b, 40) as usize, u32_at(b, 44) as usize);
    if !within(u32_at(b, 32) as usize, u32_at(b, 36) as usize) || !within(names, names_len) {
        return false;
    }
    let Ok(text) = std::str::from_utf8(&b[names..names + names_len]) else {
        return false;
    };
    (0..TABLES).all(|t| {
        let h = 48 + 16 * t;
        let (records, count, slots, cap) = (
            u32_at(b, h) as usize,
            u32_at(b, h + 4) as usize,
            u32_at(b, h + 8) as usize,
            u32_at(b, h + 12) as usize,
        );
        within(records, count * RECORD)
            && within(slots, cap * 4)
            && (cap == 0 || cap.is_power_of_two())
            && (0..count).all(|i| {
                let r = records + i * RECORD;
                let (at, len) = (u32_at(b, r) as usize, u32_at(b, r + 4) as usize);
                at.checked_add(len).is_some_and(|end| end <= names_len)
                    && text.is_char_boundary(at)
                    && text.is_char_boundary(at + len)
            })
            && (0..cap).all(|i| (u32_at(b, slots + 4 * i) as usize) <= count)
    })
}

/// Makes the index of the program text `text`.
fn make(text: &[u8]) -> Result<Vec<u8>, String> {
    let s = std::str::from_utf8(text).map_err(|e| format!("stream did not contain valid UTF-8: {e}"))?;
    let outline: Outline = serde_json::from_str(s).map_err(|e| e.to_string())?;
    let base = s.as_ptr() as usize;
    let place = |raw: &RawValue| ((raw.get().as_ptr() as usize - base) as u64, raw.get().len());
    let mut names: Vec<u8> = Vec::new();
    let tables: [Vec<(&str, u64, usize)>; TABLES] =
        [&outline.globals, &outline.modules, &outline.inits, &outline.effects].map(|m| {
            m.iter()
                .map(|(k, v)| {
                    let (at, len) = place(v);
                    (k.as_str(), at, len)
                })
                .collect()
        });
    let meta = Meta {
        version: outline.version,
        entries: outline.entries,
        boot: outline.boot,
        problems: outline.problems,
        link: outline.link,
        files_dir: outline.files_dir,
        sources: match outline.sources {
            Some(raw) => {
                let (at, len) = place(raw);
                Some((
                    at,
                    u32::try_from(len).map_err(|_| "sources larger than 4 GB".to_string())?,
                ))
            }
            None => None,
        },
    };
    let meta = serde_json::to_vec(&meta).map_err(|e| e.to_string())?;

    let mut out = vec![0u8; HEADER];
    out[..8].copy_from_slice(MAGIC);
    put_u32(&mut out, 8, FORMAT);
    put_u64(&mut out, 16, text.len() as u64);
    put_u64(&mut out, 24, fingerprint(text));
    let at = out.len() as u32;
    put_u32(&mut out, 32, at);
    put_u32(&mut out, 36, meta.len() as u32);
    out.extend_from_slice(&meta);
    for (t, entries) in tables.iter().enumerate() {
        align(&mut out);
        let records = out.len();
        for &(name, at, len) in entries {
            let len32 = u32::try_from(len).map_err(|_| format!("{name}: a part larger than 4 GB"))?;
            out.extend_from_slice(&(names.len() as u32).to_le_bytes());
            out.extend_from_slice(&(name.len() as u32).to_le_bytes());
            out.extend_from_slice(&at.to_le_bytes());
            out.extend_from_slice(&len32.to_le_bytes());
            out.extend_from_slice(&0u32.to_le_bytes());
            names.extend_from_slice(name.as_bytes());
        }
        let cap = if entries.is_empty() {
            0
        } else {
            (entries.len() * 2).next_power_of_two()
        };
        let slots = out.len();
        out.resize(slots + 4 * cap, 0);
        for (i, &(name, ..)) in entries.iter().enumerate() {
            let mut at = name_hash(name) as usize & (cap - 1);
            while u32_at(&out, slots + 4 * at) != 0 {
                at = (at + 1) & (cap - 1);
            }
            put_u32(&mut out, slots + 4 * at, i as u32 + 1);
        }
        let h = 48 + 16 * t;
        put_u32(&mut out, h, records as u32);
        put_u32(&mut out, h + 4, entries.len() as u32);
        put_u32(&mut out, h + 8, slots as u32);
        put_u32(&mut out, h + 12, cap as u32);
    }
    let at = out.len() as u32;
    put_u32(&mut out, 40, at);
    put_u32(&mut out, 44, names.len() as u32);
    out.extend_from_slice(&names);
    u32::try_from(out.len()).map_err(|_| "an index larger than 4 GB".to_string())?;
    Ok(out)
}

fn align(out: &mut Vec<u8>) {
    out.resize(out.len().next_multiple_of(8), 0);
}

fn u32_at(b: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(b[at..at + 4].try_into().unwrap_or([0; 4]))
}

fn u64_at(b: &[u8], at: usize) -> u64 {
    u64::from_le_bytes(b[at..at + 8].try_into().unwrap_or([0; 8]))
}

fn put_u32(b: &mut [u8], at: usize, v: u32) {
    b[at..at + 4].copy_from_slice(&v.to_le_bytes());
}

fn put_u64(b: &mut [u8], at: usize, v: u64) {
    b[at..at + 8].copy_from_slice(&v.to_le_bytes());
}

/// FNV-1a: a name's place in a table, the same in every process and on every system.
fn name_hash(name: &str) -> u64 {
    name.bytes().fold(0xcbf2_9ce4_8422_2325, |h, b| {
        (h ^ b as u64).wrapping_mul(0x0000_0100_0000_01b3)
    })
}

/// A hash of a whole source, eight bytes at a time: enough to tell one version of a program file from another, fast
/// enough to run on every start (a few milliseconds for a fourteen-megabyte prelude).
fn fingerprint(text: &[u8]) -> u64 {
    let mut h: u64 = 0x9e37_79b9_7f4a_7c15 ^ text.len() as u64;
    let (chunks, rest) = text.as_chunks::<8>();
    for c in chunks {
        let w = u64::from_le_bytes(*c);
        h = (h ^ w).wrapping_mul(0xff51_afd7_ed55_8ccd).rotate_left(29);
    }
    for &b in rest {
        h = (h ^ b as u64).wrapping_mul(0xc4ce_b9fe_1a85_ec53);
    }
    h ^ (h >> 33)
}

/// The indexes of a program and of the preludes it is built against, nearest first, read as one: a name is the
/// program's own when it has it, a prelude's otherwise, as the program's own declaration comes first.
#[derive(Default)]
pub struct Places {
    /// The program files, the deepest prelude first and the program last.
    images: Vec<Rc<Image>>,
    /// Where each image's entries begin among all of them, per table.
    bases: [Vec<usize>; TABLES],
    totals: [usize; TABLES],
    /// Where each set of images added together begins: a program loaded, then each added to it ([`Places::with`]).
    tiers: Vec<usize>,
}

impl Places {
    pub fn new(images: Vec<Image>) -> Places {
        Places::of(images.into_iter().map(Rc::new).collect())
    }

    fn of(images: Vec<Rc<Image>>) -> Places {
        let mut bases: [Vec<usize>; TABLES] = Default::default();
        let mut totals = [0; TABLES];
        for t in [Table::Globals, Table::Modules, Table::Inits, Table::Effects] {
            for image in &images {
                bases[t as usize].push(totals[t as usize]);
                totals[t as usize] += image.len(t);
            }
        }
        let tiers = if images.is_empty() { Vec::new() } else { vec![0] };
        Places {
            images,
            bases,
            totals,
            tiers,
        }
    }

    /// These places and `more` after them: every entry these have keeps its place. A name both declare is found
    /// where these have it: what is added declares only such parts as these do ([`super::Logic::add`]).
    pub fn with(&self, more: Vec<Image>) -> Places {
        let mut tiers = self.tiers.clone();
        if !more.is_empty() {
            tiers.push(self.images.len());
        }
        let mut places = Places::of(
            self.images
                .iter()
                .cloned()
                .chain(more.into_iter().map(Rc::new))
                .collect(),
        );
        places.tiers = tiers;
        places
    }

    pub fn images(&self) -> &[Rc<Image>] {
        &self.images
    }

    /// How many entries `table` has across the images, a name both have counted in each.
    pub fn count(&self, table: Table) -> usize {
        self.totals[table as usize]
    }

    /// The place among all entries of `table` of the one named `name`: the program's own first, then each prelude's,
    /// the nearest first, so a program can stand in for what a prelude declares. Of programs added to a loaded one,
    /// the one loaded first has it: one added declares only parts the same as those loaded.
    pub fn find(&self, table: Table, name: &str) -> Option<usize> {
        let ends = self.tiers.iter().skip(1).copied().chain([self.images.len()]);
        self.tiers.iter().zip(ends).find_map(|(&start, end)| {
            (start..end).rev().find_map(|k| {
                self.images[k]
                    .find(table, name)
                    .map(|j| self.bases[table as usize][k] + j)
            })
        })
    }

    /// A global's place, by its id.
    pub fn global(&self, id: &str) -> Option<usize> {
        self.find(Table::Globals, id)
    }

    /// The image entry `i` of `table` is in (its place among the images, and the image), and its place there.
    pub fn at(&self, table: Table, i: usize) -> (u16, &Image, usize) {
        let bases = &self.bases[table as usize];
        let k = bases.partition_point(|&b| b <= i) - 1;
        (k as u16, &self.images[k], i - bases[k])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PROGRAM: &str = r#"{"version":1,"entries":{"page":"a.ts#f@1"},"globals":{"a.ts#f@1":{"init":{"k":"lit","v":1}},"b.ts#g@2":{"init":{"k":"undef"}}},"modules":{"a.ts":{"f":{"k":"ref","id":"a.ts#f@1"}}},"effects":{"a.ts":[]}}"#;

    fn text_at(image: &Image, table: Table, name: &str) -> String {
        let (at, len) = image.place(table, image.find(table, name).unwrap());
        PROGRAM[at as usize..at as usize + len].to_string()
    }

    #[test]
    fn finds_each_part_by_name() {
        let image = Image::of_text(PROGRAM).unwrap();
        assert_eq!(image.len(Table::Globals), 2);
        assert_eq!(text_at(&image, Table::Globals, "b.ts#g@2"), r#"{"init":{"k":"undef"}}"#);
        assert_eq!(
            text_at(&image, Table::Modules, "a.ts"),
            r#"{"f":{"k":"ref","id":"a.ts#f@1"}}"#
        );
        assert_eq!(text_at(&image, Table::Effects, "a.ts"), "[]");
        assert_eq!(image.find(Table::Globals, "c.ts#h@3"), None);
        assert_eq!(image.find(Table::Inits, "a.ts"), None);
        assert_eq!(image.meta().unwrap().entries["page"], "a.ts#f@1");
    }

    #[cfg(unix)]
    #[test]
    fn an_index_of_another_version_of_the_file_is_not_used() {
        let dir = private_dir("version");
        let path = dir.join("program.json");
        std::fs::write(&path, PROGRAM).unwrap();
        assert!(Image::write(&path).unwrap().1);
        assert!(!Image::write(&path).unwrap().1, "a current index is not written again");
        let written = std::fs::read(path_of(&path)).unwrap();
        assert!(matches!(Image::open(&path).unwrap().bytes, Bytes::Mapped(_)));
        // The same length, another text: the index written for the first is not read for it.
        let changed = PROGRAM.replace("b.ts#g@2", "b.ts#h@2");
        std::fs::write(&path, &changed).unwrap();
        let image = Image::open(&path).unwrap();
        assert!(matches!(image.bytes, Bytes::Made(_)));
        assert!(image.find(Table::Globals, "b.ts#h@2").is_some());
        // A damaged index is not read either.
        std::fs::write(&path, PROGRAM).unwrap();
        std::fs::write(path_of(&path), &written[..written.len() - 5]).unwrap();
        assert!(matches!(Image::open(&path).unwrap().bytes, Bytes::Made(_)));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[cfg(unix)]
    fn private_dir(name: &str) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("lyite-image-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).unwrap();
        dir
    }

    /// Every name the partial file could have is a link to a file elsewhere: the write fails or makes a new file,
    /// and the file the links point to is never written.
    #[cfg(unix)]
    #[test]
    fn a_planted_link_is_never_followed() {
        let dir = private_dir("link");
        let path = dir.join("program.json");
        std::fs::write(&path, PROGRAM).unwrap();
        let target = dir.join("target.txt");
        std::fs::write(&target, "untouched").unwrap();
        // The partial's name is random, so the link is planted under the names a write tries: `open` is given
        // `create_new` and `O_NOFOLLOW`, which a link under the exact name makes fail rather than be followed.
        let partial = PathBuf::from(format!("{}.0000000000000000.partial", path_of(&path).display()));
        std::os::unix::fs::symlink(&target, &partial).unwrap();
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create_new(true);
        std::os::unix::fs::OpenOptionsExt::custom_flags(&mut options, O_NOFOLLOW);
        assert!(options.open(&partial).is_err(), "a link under the name is not opened");
        Image::write(&path).unwrap();
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "untouched");
        assert!(
            std::fs::symlink_metadata(&partial).unwrap().file_type().is_symlink(),
            "the link is left as it was"
        );
        assert!(matches!(Image::open(&path).unwrap().bytes, Bytes::Mapped(_)));
        // A link planted where the index goes is replaced, not written through.
        std::fs::remove_file(path_of(&path)).unwrap();
        std::os::unix::fs::symlink(&target, path_of(&path)).unwrap();
        Image::write(&path).unwrap();
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "untouched");
        assert!(!std::fs::symlink_metadata(path_of(&path))
            .unwrap()
            .file_type()
            .is_symlink());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn an_index_others_can_write_is_not_used() {
        use std::os::unix::fs::PermissionsExt;
        let dir = private_dir("loose");
        let path = dir.join("program.json");
        std::fs::write(&path, PROGRAM).unwrap();
        Image::write(&path).unwrap();
        assert!(matches!(Image::open(&path).unwrap().bytes, Bytes::Mapped(_)));
        std::fs::set_permissions(path_of(&path), std::fs::Permissions::from_mode(0o666)).unwrap();
        assert!(matches!(Image::open(&path).unwrap().bytes, Bytes::Made(_)));
        std::fs::set_permissions(path_of(&path), std::fs::Permissions::from_mode(0o644)).unwrap();
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o775)).unwrap();
        let image = Image::open(&path).unwrap();
        assert!(matches!(image.bytes, Bytes::Made(_)));
        assert!(image.find(Table::Globals, "b.ts#g@2").is_some());
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn no_index_is_written_where_others_can_write() {
        use std::os::unix::fs::PermissionsExt;
        let dir = private_dir("shared");
        let path = dir.join("program.json");
        std::fs::write(&path, PROGRAM).unwrap();
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o777)).unwrap();
        let refused = Image::write(&path).unwrap_err();
        assert!(refused.contains("other users can write"), "{refused}");
        assert!(!path_of(&path).exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
