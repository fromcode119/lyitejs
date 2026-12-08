//! ICU's own binary data, for the services whose data is too large to build into the binary (collation): read from
//! `lyite-icu.dat`, mapped into memory once, so every process on a machine shares its pages.
//!
//! The file is found at `LYITE_ICU_DATA` when that is set, otherwise beside the running binary
//! (`<dir>/lyite-icu.dat`), otherwise in `data/` beside the binary's directory (`<dir>/../data/lyite-icu.dat`). It holds the files
//! of ICU 78.3's data package as the production Node carries them (`coll/ucadata.icu`, `coll/<locale>.res`), in a
//! small container: `LYICU078`, a count, then `(name offset, name length, data offset, data length)` for each file,
//! little-endian. Its FNV-1a hash must be [`HASH`]; any other file is not used.

use std::sync::OnceLock;

/// The FNV-1a 64-bit hash of the one data file this build reads.
pub const HASH: u64 = 0xc3ae510eda1a771c;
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

#[cfg(not(unix))]
fn map(path: &std::path::Path) -> std::io::Result<&'static [u8]> {
    Ok(Box::leak(std::fs::read(path)?.into_boxed_slice()))
}
