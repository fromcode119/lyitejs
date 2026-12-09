//! ICU's own binary data, for the services whose data is too large to build into the binary (collation): read from
//! `lyite-icu.dat`, mapped into memory once, so every process on a machine shares its pages.
//!
//! The file is found at `LYITE_ICU_DATA` when that is set, otherwise beside the running binary
//! (`<dir>/lyite-icu.dat`), otherwise in `data/` beside the binary's directory (`<dir>/../data/lyite-icu.dat`). It holds the files
//! of ICU 78.3's data package as the production Node carries them (`coll/ucadata.icu`, `coll/<locale>.res`), in a
//! small container: `LYICU078`, a count, then `(name offset, name length, data offset, data length)` for each file,
//! little-endian. Its FNV-1a hash must be [`HASH`]; any other file is not used.

use super::icu_fallback_data::{DEFAULT_SCRIPT, PARENT_LOCALES};
use std::sync::OnceLock;

/// The FNV-1a 64-bit hash of the one data file this build reads.
pub const HASH: u64 = 0x43d358442c9b59b6;
const MAGIC: &[u8; 8] = b"LYICU078";

/// The data file, or why it could not be used.
fn file() -> Result<&'static [u8], String> {
    static FILE: OnceLock<Result<&'static [u8], String>> = OnceLock::new();
    FILE.get_or_init(|| {
        let path = match std::env::var_os("LYITE_ICU_DATA") {
            Some(p) => std::path::PathBuf::from(p),
            None => {
                let dir = std::env::current_exe()
                    .ok()
                    .and_then(|e| e.parent().map(std::path::Path::to_path_buf))
                    .ok_or("the directory of the running binary is not known")?;
                let beside = dir.join("lyite-icu.dat");
                let data = dir.join("..").join("data").join("lyite-icu.dat");
                if beside.exists() {
                    beside
                } else if data.exists() {
                    data
                } else {
                    return Err(format!(
                        "lyite-icu.dat is neither at {} nor at {}",
                        beside.display(),
                        data.display()
                    ));
                }
            }
        };
        let bytes = map(&path).map_err(|e| format!("{} could not be read: {e}", path.display()))?;
        let mut h: u64 = 0xcbf29ce484222325;
        for &b in bytes {
            h = (h ^ b as u64).wrapping_mul(0x100000001b3);
        }
        // Checking the file read all of it: give the pages back, so the process holds only the ones its renders use.
        unused(bytes);
        if bytes.len() < 12 || &bytes[..8] != MAGIC || h != HASH {
            return Err(format!("{} is not the ICU data of this build", path.display()));
        }
        Ok(bytes)
    })
    .clone()
}

/// One file of ICU's data package (`coll/de.res`), or `None` when the package has no such file.
pub fn get(name: &str) -> Result<Option<&'static [u8]>, String> {
    let bytes = file()?;
    let u32_at = |o: usize| -> usize {
        bytes
            .get(o..o + 4)
            .map_or(0, |b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]) as usize)
    };
    let count = u32_at(8);
    let entry = |i: usize| -> (&[u8], usize, usize) {
        let e = 12 + 16 * i;
        let (no, nl) = (u32_at(e), u32_at(e + 4));
        (bytes.get(no..no + nl).unwrap_or(&[]), u32_at(e + 8), u32_at(e + 12))
    };
    // The names are sorted.
    let (mut lo, mut hi) = (0, count);
    while lo < hi {
        let mid = (lo + hi) / 2;
        let (n, off, len) = entry(mid);
        match n.cmp(name.as_bytes()) {
            std::cmp::Ordering::Equal => return Ok(bytes.get(off..off + len)),
            std::cmp::Ordering::Less => lo = mid + 1,
            std::cmp::Ordering::Greater => hi = mid,
        }
    }
    Ok(None)
}

#[cfg(unix)]
fn map(path: &std::path::Path) -> std::io::Result<&'static [u8]> {
    use std::os::unix::io::AsRawFd;
    extern "C" {
        fn mmap(addr: *mut u8, len: usize, prot: i32, flags: i32, fd: i32, offset: i64) -> *mut u8;
    }
    const PROT_READ: i32 = 1;
    const MAP_SHARED: i32 = 1;
    let f = std::fs::File::open(path)?;
    let len = f.metadata()?.len() as usize;
    if len == 0 {
        return Ok(&[]);
    }
    // The mapping outlives the file handle and is never unmapped: the data is read for the life of the process.
    let p = unsafe { mmap(std::ptr::null_mut(), len, PROT_READ, MAP_SHARED, f.as_raw_fd(), 0) };
    if p.is_null() || p as isize == -1 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(unsafe { std::slice::from_raw_parts(p, len) })
}

/// Takes the pages of a mapped file out of this process's memory, where the system can: a page read again is
/// brought back from the file cache, which every process shares.
fn unused(bytes: &'static [u8]) {
    #[cfg(target_os = "linux")]
    {
        extern "C" {
            fn madvise(addr: *mut u8, len: usize, advice: i32) -> i32;
        }
        const MADV_DONTNEED: i32 = 4;
        const PAGE: usize = 4096;
        let start = bytes.as_ptr() as usize;
        let from = start.next_multiple_of(PAGE);
        let to = (start + bytes.len()) / PAGE * PAGE;
        if to > from {
            // SAFETY: whole pages inside a read-only shared file mapping that lives as long as the process. Dropping
            // them from the process changes nothing a read sees: each is read again from the file.
            unsafe { madvise(from as *mut u8, to - from, MADV_DONTNEED) };
        }
    }
    #[cfg(not(target_os = "linux"))]
    let _ = bytes;
}

#[cfg(not(unix))]
fn map(path: &std::path::Path) -> std::io::Result<&'static [u8]> {
    Ok(Box::leak(std::fs::read(path)?.into_boxed_slice()))
}

/// A resource bundle of a tree (`unit`, `en`), opened with the tree's pool bundle when it uses one; `None` when
/// the data has no such bundle.
pub fn bundle(tree: &str, name: &str) -> Result<Option<super::icu_res::Bundle>, String> {
    let Some(bytes) = get(&format!("{tree}/{name}.res"))? else {
        return Ok(None);
    };
    let pool = if super::icu_res::Bundle::uses_pool(bytes) {
        get(&format!("{tree}/pool.res"))?
    } else {
        None
    };
    Ok(super::icu_res::Bundle::open(bytes, pool))
}

/// The parent of a bundle in a tree: its `%%Parent`, otherwise the name without its last subtag, `root` after a
/// language; `None` above the root.
fn parent(tree: &str, name: &str, requested: &str) -> Result<Option<String>, String> {
    if name == "root" {
        return Ok(None);
    }
    if let Some(b) = bundle(tree, name)? {
        let root = b.root();
        if root.get("%%ParentIsRoot").is_some() {
            return Ok(Some("root".to_string()));
        }
        if let Some(p) = root.get("%%Parent").and_then(|p| p.string()) {
            return Ok(Some(p));
        }
    }
    Ok(Some(parent_id(name, requested).unwrap_or_else(|| "root".to_string())))
}

/// A language's (or language-region's) default script, `Latn` when the tables name none.
fn default_script(language: &str, region: &str) -> &'static str {
    let find = |key: &str| {
        DEFAULT_SCRIPT
            .binary_search_by(|(k, _)| (*k).cmp(key))
            .ok()
            .map(|i| DEFAULT_SCRIPT[i].1)
    };
    (if region.is_empty() {
        None
    } else {
        find(&format!("{language}_{region}"))
    })
    .or_else(|| find(language))
    .unwrap_or("Latn")
}

/// The language, script and region of a locale ID, or `None` when it has more (a variant).
fn subtags(name: &str) -> Option<(&str, &str, &str)> {
    let mut parts = name.split('_');
    let language = parts.next()?;
    let mut script = "";
    let mut region = "";
    let mut next = parts.next();
    if let Some(s) = next.filter(|s| s.len() == 4 && s.bytes().all(|b| b.is_ascii_alphabetic())) {
        script = s;
        next = parts.next();
    }
    if let Some(r) = next.filter(|r| {
        (r.len() == 2 && r.bytes().all(|b| b.is_ascii_alphabetic()))
            || (r.len() == 3 && r.bytes().all(|b| b.is_ascii_digit()))
    }) {
        region = r;
        next = parts.next();
    }
    next.is_none().then_some((language, script, region))
}

/// ICU's `getParentLocaleID` for a bundle opened with fallback through root: the parent CLDR names, or one found
/// from the default scripts (CLDR-15265); `None` when the next is root.
fn parent_id(name: &str, requested: &str) -> Option<String> {
    let chop = || name.rfind('_').map(|i| name[..i].to_string());
    let Some((language, script, region)) = subtags(name).filter(|_| !name.ends_with('_')) else {
        return chop();
    };
    if let Ok(i) = PARENT_LOCALES.binary_search_by(|(k, _)| (*k).cmp(name)) {
        return Some(PARENT_LOCALES[i].1.to_string());
    }
    match (script.is_empty(), region.is_empty()) {
        (false, false) if default_script(language, region) == script => Some(format!("{language}_{region}")),
        (false, false) => Some(format!("{language}_{script}")),
        (true, false) => {
            let asked = subtags(requested).map_or("", |(_, s, _)| s);
            let script = if asked.is_empty() {
                default_script(language, region)
            } else {
                asked
            };
            Some(format!("{language}_{script}"))
        }
        (false, true) => (default_script(language, "") == script).then(|| language.to_string()),
        (true, true) => None,
    }
}

/// The bundles a locale reads through, as ICU falls back: the bundle it opens to (itself or its nearest ancestor
/// that exists, `%%ALIAS` followed), then each parent up to `root`.
pub fn chain(tree: &str, locale: &str) -> Result<Vec<(String, super::icu_res::Bundle)>, String> {
    let mut out: Vec<(String, super::icu_res::Bundle)> = Vec::new();
    let mut name = locale.to_string();
    for _ in 0..24 {
        match bundle(tree, &name)? {
            Some(b) => match b.root().get("%%ALIAS").and_then(|a| a.string()) {
                Some(target) if out.is_empty() => {
                    name = target;
                    continue;
                }
                _ => out.push((name.clone(), b)),
            },
            None if name == "root" => break,
            None => {}
        }
        match parent(tree, &name, locale)? {
            Some(p) => name = p,
            None => break,
        }
    }
    Ok(out)
}

/// The value at a path (`unitsShort/length/meter`) for a locale, looked up through its chain; an alias
/// (`/LOCALE/unitsShort`) on the way is followed from the same locale.
pub fn lookup(tree: &str, locale: &str, path: &str) -> Result<Option<super::icu_res::Res>, String> {
    lookup_depth(tree, locale, path, 0)
}

fn lookup_depth(tree: &str, locale: &str, path: &str, depth: usize) -> Result<Option<super::icu_res::Res>, String> {
    if depth > 8 {
        return Ok(None);
    }
    let segments: Vec<&str> = path.split('/').filter(|s| !s.is_empty()).collect();
    for (_, b) in chain(tree, locale)? {
        let mut r = b.root();
        let mut found = true;
        for (i, seg) in segments.iter().enumerate() {
            match r.get(seg) {
                Some(next) => match next.alias() {
                    Some(target) => {
                        let Some(rest) = target.strip_prefix("/LOCALE/") else {
                            found = false;
                            break;
                        };
                        let mut redirected = rest.to_string();
                        for s in &segments[i + 1..] {
                            redirected.push('/');
                            redirected.push_str(s);
                        }
                        return lookup_depth(tree, locale, &redirected, depth + 1);
                    }
                    None => r = next,
                },
                None => {
                    found = false;
                    break;
                }
            }
        }
        if found {
            return Ok(Some(r));
        }
    }
    Ok(None)
}

/// Every table at a path through a locale's chain, child first, as `ures_getAllItemsWithFallback` visits them;
/// aliases on the way followed from the same locale.
pub fn tables(tree: &str, locale: &str, path: &str) -> Result<Vec<super::icu_res::Res>, String> {
    let mut out = Vec::new();
    tables_depth(tree, locale, path, 0, &mut out)?;
    Ok(out)
}

fn tables_depth(
    tree: &str,
    locale: &str,
    path: &str,
    depth: usize,
    out: &mut Vec<super::icu_res::Res>,
) -> Result<(), String> {
    if depth > 8 {
        return Ok(());
    }
    let segments: Vec<&str> = path.split('/').filter(|s| !s.is_empty()).collect();
    for (_, b) in chain(tree, locale)? {
        let mut r = Some(b.root());
        for (i, seg) in segments.iter().enumerate() {
            let Some(next) = r.and_then(|x| x.get(seg)) else {
                r = None;
                break;
            };
            if let Some(target) = next.alias() {
                if let Some(rest) = target.strip_prefix("/LOCALE/") {
                    let mut redirected = rest.to_string();
                    for s in &segments[i + 1..] {
                        redirected.push('/');
                        redirected.push_str(s);
                    }
                    tables_depth(tree, locale, &redirected, depth + 1, out)?;
                }
                r = None;
                break;
            }
            r = Some(next);
        }
        if let Some(t) = r.filter(|t| t.is_table()) {
            out.push(t);
        }
    }
    Ok(())
}
