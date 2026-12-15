//! A string as the interpreter holds it: shared, immutable text behind one pointer.
//!
//! A value holds a string as one pointer (a `Rc<str>` takes two), so every value is two words, not three. The text
//! sits right after a small header that counts the owners and remembers two things a property lookup wants: the
//! text's hash, worked out the first time it is asked for, and whether this string is the one copy of its text kept
//! for property names ([`super::props::intern`]). Two such copies are equal only when they are the same memory, so
//! a lookup compares their addresses and never their text, and a key's hash is never worked out twice.

use std::alloc::{alloc, dealloc, handle_alloc_error, realloc, Layout};
use std::borrow::Borrow;
use std::cell::Cell;
use std::collections::hash_map::RandomState;
use std::fmt;
use std::hash::{BuildHasher, Hash, Hasher};
use std::ops::Deref;
use std::ptr::NonNull;
use std::rc::Rc;
use std::sync::OnceLock;

use super::sealed::SEALED;

/// What comes before the text.
#[repr(C)]
struct Head {
    /// The owners, or [`super::sealed::SEALED`] ([`Str::seal`]).
    count: Cell<u32>,
    /// The text's [`text_hash`], or 0 until it is first asked for.
    hash: Cell<u32>,
    len: u32,
    /// [`INTERNED`].
    flags: Cell<u32>,
}

/// This string is the one copy of its text kept for property names.
const INTERNED: u32 = 1;
/// The block is [`room`] for the text, not its exact size ([`Str::append`]).
const GROWN: u32 = 2;

const HEAD: usize = std::mem::size_of::<Head>();

/// The size of the block of a string that has been added to: the block's `bytes` rounded up to an eighth of the power
/// of two below them. A text added to piece by piece then moves once per eighth it grows by, not once per piece, and
/// no more than an eighth of the block is ever empty.
fn room(bytes: usize) -> usize {
    let step = (bytes.next_power_of_two() / 16).max(16);
    bytes.next_multiple_of(step)
}

/// The longest text a string holds: its length must fit the header.
const MAX_LEN: usize = (u32::MAX as usize) - HEAD;

/// Shared text; cloning it adds an owner.
pub struct Str(NonNull<Head>);

/// The seed of every [`text_hash`] in this process, chosen at random the first time a text is hashed.
///
/// Keys come from request data, so with a seed anyone can read, texts could be picked that all fall on the same
/// slots of an object's index and turn each lookup into a walk through all of them. A seed nobody outside the
/// process knows leaves no way to pick them. Nothing is ever ordered by hash, so the seed changes no output.
static SEED: OnceLock<u64> = OnceLock::new();

#[inline]
fn seed() -> u64 {
    *SEED.get_or_init(|| RandomState::new().hash_one(0x6c79_6974_6521_7374_u64))
}

/// Fixes the seed of [`text_hash`] before anything is hashed, so a test can run the same program under two seeds and
/// compare what it prints. Returns whether it was set: after the first hash the seed can no longer change.
#[doc(hidden)]
pub fn fix_seed_for_tests(seed: u64) -> bool {
    SEED.set(seed).is_ok()
}

/// The hash a string keeps, from its text and this process's seed: within a process the same text always has the
/// same one, never 0.
#[inline]
pub fn text_hash(s: &str) -> u32 {
    let h = foldhash::fast::FixedState::with_seed(seed()).hash_one(s.as_bytes());
    // Folded to 32 bits, the high half mixed in; 0 means "not worked out yet", so it is never the hash.
    (((h >> 32) ^ h) as u32) | 1
}

impl Str {
    fn layout(len: usize) -> Layout {
        // The header's alignment and a whole number of words, as the allocator hands them out anyway.
        Layout::from_size_align(HEAD + len, std::mem::align_of::<Head>()).expect("a string's size")
    }

    /// The layout this string's block was allocated with.
    fn own_layout(&self) -> Layout {
        let head = self.head();
        let len = head.len as usize;
        if head.flags.get() & GROWN == 0 {
            Str::layout(len)
        } else {
            Str::layout(room(HEAD + len) - HEAD)
        }
    }

    /// Adds `more` to the end of the text where it is, when nothing else holds this string; returns whether it did.
    /// A loop that builds a long text with `+=` would otherwise copy all of it for each piece.
    pub fn append(&mut self, more: &str) -> bool {
        let head = self.head();
        // Another owner reads the text as it was; the copy kept for property names is found by its text.
        if head.count.get() != 1 || head.flags.get() & INTERNED != 0 {
            return false;
        }
        let (old, flags) = (self.own_layout(), head.flags.get());
        let (from, len) = (head.len as usize, head.len as usize + more.len());
        if len > MAX_LEN / 2 {
            return false;
        }
        let new = Str::layout(room(HEAD + len) - HEAD);
        // SAFETY: the block was allocated with `old`, and the new size is not zero. This is its only owner and it is
        // borrowed for writing, so nothing reads the text meanwhile. The new block is large enough for the header and
        // `len` bytes; `more` is written right after the text there was, and two UTF-8 texts joined are UTF-8.
        unsafe {
            let mut p = self.0.as_ptr().cast::<u8>();
            if new.size() != old.size() {
                p = realloc(p, old, new.size());
                let Some(moved) = NonNull::new(p.cast::<Head>()) else {
                    handle_alloc_error(new)
                };
                self.0 = moved;
            }
            p.add(HEAD + from).copy_from_nonoverlapping(more.as_ptr(), more.len());
            self.0.as_ptr().write(Head {
                count: Cell::new(1),
                hash: Cell::new(0),
                len: len as u32,
                flags: Cell::new(flags | GROWN),
            });
        }
        true
    }

    /// A string of `len` bytes that `fill` writes, all of them, as UTF-8.
    ///
    /// # Safety
    ///
    /// `fill` must write every byte of the slice it is given, and what it writes must be UTF-8.
    unsafe fn build(len: usize, fill: impl FnOnce(&mut [u8])) -> Str {
        assert!(len <= MAX_LEN, "a string longer than this runtime holds");
        let layout = Str::layout(len);
        // SAFETY: the layout has a size of at least `HEAD`, which is not zero.
        let p = unsafe { alloc(layout) };
        let Some(head) = NonNull::new(p.cast::<Head>()) else {
            handle_alloc_error(layout)
        };
        // SAFETY: the block is `HEAD + len` bytes aligned for `Head`; the header is written first, then the `len`
        // bytes after it, through a slice of exactly that memory, which `fill` writes whole (the caller's promise).
        unsafe {
            head.as_ptr().write(Head {
                count: Cell::new(1),
                hash: Cell::new(0),
                len: len as u32,
                flags: Cell::new(0),
            });
            fill(std::slice::from_raw_parts_mut(p.add(HEAD), len));
        }
        Str(head)
    }

    #[inline]
    fn head(&self) -> &Head {
        // SAFETY: the header lives as long as any owner does, and this is one.
        unsafe { self.0.as_ref() }
    }

    /// The text.
    #[inline]
    pub fn as_str(&self) -> &str {
        let len = self.head().len as usize;
        // SAFETY: `len` bytes of UTF-8 follow the header (see `build`) and are never written again.
        unsafe {
            std::str::from_utf8_unchecked(std::slice::from_raw_parts(self.0.as_ptr().cast::<u8>().add(HEAD), len))
        }
    }

    /// Whether `a` and `b` are the same string, not only the same text.
    #[inline]
    pub fn ptr_eq(a: &Str, b: &Str) -> bool {
        a.0 == b.0
    }

    /// The address of the string, for a comparison by identity.
    #[inline]
    pub fn as_ptr(&self) -> *const u8 {
        self.0.as_ptr().cast::<u8>()
    }

    /// The text's [`text_hash`], worked out once.
    #[inline]
    pub fn hash32(&self) -> u32 {
        let h = self.head().hash.get();
        if h != 0 {
            return h;
        }
        let h = text_hash(self.as_str());
        self.head().hash.set(h);
        h
    }

    /// The text's hash when it has been worked out already.
    #[inline]
    pub fn kept_hash(&self) -> Option<u32> {
        match self.head().hash.get() {
            0 => None,
            h => Some(h),
        }
    }

    /// Records the text's hash, worked out by the caller with [`text_hash`].
    pub(super) fn keep_hash(&self, h: u32) {
        debug_assert_eq!(h, text_hash(self.as_str()));
        self.head().hash.set(h);
    }

    /// Stops counting the string's owners ([`super::sealed`]), with its hash worked out first, so that taking,
    /// letting go of and hashing it no longer write its memory. It is never freed after this.
    pub fn seal(&self) {
        self.hash32();
        self.head().count.set(SEALED);
    }

    /// Whether this string is sealed ([`Str::seal`]).
    #[inline]
    pub fn is_sealed(&self) -> bool {
        self.head().count.get() == SEALED
    }

    /// Whether this is the one copy of its text kept for property names.
    #[inline]
    pub fn is_interned(&self) -> bool {
        self.head().flags.get() & INTERNED != 0
    }

    /// Marks this string as the one copy of its text kept for property names; only [`super::props::intern`] does.
    pub(super) fn set_interned(&self) {
        self.head().flags.set(self.head().flags.get() | INTERNED);
    }

    /// `x` and `y` joined: one allocation and one copy.
    pub fn concat(x: &str, y: &str) -> Str {
        // SAFETY: both halves are written, and two UTF-8 texts joined are UTF-8.
        unsafe {
            Str::build(x.len() + y.len(), |out| {
                let (head, tail) = out.split_at_mut(x.len());
                head.copy_from_slice(x.as_bytes());
                tail.copy_from_slice(y.as_bytes());
            })
        }
    }

    /// The texts of `parts` joined.
    pub fn join(parts: &[&str]) -> Str {
        let len = parts.iter().map(|p| p.len()).sum();
        // SAFETY: the parts are written one after another and fill the whole length; UTF-8 joined is UTF-8.
        unsafe {
            Str::build(len, |out| {
                let mut at = 0;
                for p in parts {
                    out[at..at + p.len()].copy_from_slice(p.as_bytes());
                    at += p.len();
                }
            })
        }
    }
}

impl Drop for Str {
    #[inline]
    fn drop(&mut self) {
        let head = self.head();
        let n = head.count.get();
        if n == SEALED {
            return;
        }
        if n != 1 {
            head.count.set(n - 1);
            return;
        }
        self.free();
    }
}

impl Str {
    /// The last owner let go.
    #[cold]
    fn free(&mut self) {
        let layout = self.own_layout();
        // SAFETY: this was the last owner, so nothing reads the block again; it was allocated with this layout.
        unsafe { dealloc(self.0.as_ptr().cast::<u8>(), layout) };
    }
}

impl Clone for Str {
    #[inline]
    fn clone(&self) -> Str {
        let head = self.head();
        let n = head.count.get();
        if n < SEALED - 1 {
            head.count.set(n + 1);
        } else if n != SEALED {
            // As `Rc` does when its count would overflow.
            std::process::abort();
        }
        Str(self.0)
    }
}

impl Deref for Str {
    type Target = str;
    #[inline]
    fn deref(&self) -> &str {
        self.as_str()
    }
}

impl AsRef<str> for Str {
    #[inline]
    fn as_ref(&self) -> &str {
        self.as_str()
    }
}

impl Borrow<str> for Str {
    #[inline]
    fn borrow(&self) -> &str {
        self.as_str()
    }
}

impl PartialEq for Str {
    #[inline]
    fn eq(&self, other: &Str) -> bool {
        if Str::ptr_eq(self, other) {
            return true;
        }
        let (a, b) = (self.head(), other.head());
        if a.len != b.len || (a.flags.get() & b.flags.get() & INTERNED != 0) {
            return false;
        }
        let (ha, hb) = (a.hash.get(), b.hash.get());
        if ha != 0 && hb != 0 && ha != hb {
            return false;
        }
        self.as_str() == other.as_str()
    }
}
impl Eq for Str {}

impl PartialEq<str> for Str {
    #[inline]
    fn eq(&self, other: &str) -> bool {
        self.as_str() == other
    }
}
impl PartialEq<&str> for Str {
    #[inline]
    fn eq(&self, other: &&str) -> bool {
        self.as_str() == *other
    }
}
impl PartialEq<Str> for str {
    #[inline]
    fn eq(&self, other: &Str) -> bool {
        self == other.as_str()
    }
}
impl PartialEq<Str> for &str {
    #[inline]
    fn eq(&self, other: &Str) -> bool {
        *self == other.as_str()
    }
}
impl PartialEq<String> for Str {
    #[inline]
    fn eq(&self, other: &String) -> bool {
        self.as_str() == other.as_str()
    }
}

impl PartialOrd for Str {
    fn partial_cmp(&self, other: &Str) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}
impl Ord for Str {
    fn cmp(&self, other: &Str) -> std::cmp::Ordering {
        self.as_str().cmp(other.as_str())
    }
}

impl Hash for Str {
    /// As the text hashes, so a map of strings can be searched with a `&str`.
    #[inline]
    fn hash<H: Hasher>(&self, h: &mut H) {
        self.as_str().hash(h)
    }
}

impl fmt::Display for Str {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(self.as_str(), f)
    }
}
impl fmt::Debug for Str {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(self.as_str(), f)
    }
}

impl Default for Str {
    fn default() -> Str {
        Str::from("")
    }
}

impl From<&str> for Str {
    #[inline]
    fn from(s: &str) -> Str {
        // SAFETY: the whole slice is copied from UTF-8 text of the same length.
        unsafe { Str::build(s.len(), |out| out.copy_from_slice(s.as_bytes())) }
    }
}
impl From<&mut str> for Str {
    fn from(s: &mut str) -> Str {
        Str::from(&*s)
    }
}
impl From<String> for Str {
    #[inline]
    fn from(s: String) -> Str {
        Str::from(s.as_str())
    }
}
impl From<&String> for Str {
    fn from(s: &String) -> Str {
        Str::from(s.as_str())
    }
}
impl From<Box<str>> for Str {
    fn from(s: Box<str>) -> Str {
        Str::from(&*s)
    }
}
impl From<std::borrow::Cow<'_, str>> for Str {
    fn from(s: std::borrow::Cow<'_, str>) -> Str {
        Str::from(&*s)
    }
}
impl From<Rc<str>> for Str {
    fn from(s: Rc<str>) -> Str {
        Str::from(&*s)
    }
}
impl From<&Str> for Str {
    fn from(s: &Str) -> Str {
        s.clone()
    }
}
impl From<char> for Str {
    fn from(c: char) -> Str {
        Str::from(c.encode_utf8(&mut [0; 4]) as &str)
    }
}
impl From<Str> for String {
    fn from(s: Str) -> String {
        s.as_str().to_owned()
    }
}
impl From<&Str> for String {
    fn from(s: &Str) -> String {
        s.as_str().to_owned()
    }
}
impl FromIterator<char> for Str {
    fn from_iter<I: IntoIterator<Item = char>>(iter: I) -> Str {
        Str::from(iter.into_iter().collect::<String>())
    }
}

impl serde::Serialize for Str {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(self.as_str())
    }
}
impl<'de> serde::Deserialize<'de> for Str {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Str, D::Error> {
        super::decode::with_text(d, |s| Str::from(s))
    }
}

/// A hasher for maps whose keys give their kept hash ([`Str::hash32`] or [`text_hash`]) as one `u32`: it only
/// spreads those bits over a word, so a lookup hashes no text.
#[derive(Default, Clone, Copy)]
pub struct KeptHash;

pub struct KeptHasher(u64);

impl BuildHasher for KeptHash {
    type Hasher = KeptHasher;
    #[inline]
    fn build_hasher(&self) -> KeptHasher {
        KeptHasher(0)
    }
}

impl Hasher for KeptHasher {
    #[inline]
    fn finish(&self) -> u64 {
        // The kept hash is already mixed; multiplying spreads it into the high bits the table reads as well.
        self.0.wrapping_mul(0x9e37_79b9_7f4a_7c15)
    }
    #[inline]
    fn write_u32(&mut self, n: u32) {
        self.0 = (self.0 << 32) ^ n as u64;
    }
    #[inline]
    fn write_usize(&mut self, n: usize) {
        // An address: its low bits are alignment, the rest is spread by `finish`.
        self.0 = (n >> 3) as u64;
    }
    fn write(&mut self, bytes: &[u8]) {
        // Only kept hashes are written here; anything else is still hashed, if slowly.
        for b in bytes {
            self.0 = self.0.rotate_left(8) ^ *b as u64;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_string_nothing_else_holds_is_added_to_and_any_other_is_left_as_it_is() {
        let mut s = Str::from("я");
        let mut text = String::from("я");
        for i in 0..3000 {
            let more = ["", "a", "€uro", "a longer piece of text than the others are"][i % 4];
            s.hash32();
            assert!(s.append(more));
            text.push_str(more);
            assert_eq!(s.as_str(), text);
            assert_eq!(s, Str::from(text.as_str()), "with the hash of the new text");
        }
        assert!(s.own_layout().size() >= HEAD + s.len());
        assert!(s.own_layout().size() <= (HEAD + s.len()) * 9 / 8 + 16);
        let held = s.clone();
        assert!(!s.append("more"));
        assert_eq!(held.as_str(), text);
        drop(held);
        assert!(s.append("more"));
        let mut sealed = Str::from("sealed");
        sealed.seal();
        assert!(!sealed.append("more"));
    }

    #[test]
    fn holds_text_and_counts_owners() {
        let a = Str::from("hello");
        let b = a.clone();
        assert_eq!(&*b, "hello");
        assert!(Str::ptr_eq(&a, &b));
        drop(a);
        assert_eq!(b.as_str(), "hello");
        assert_eq!(Str::concat("ab", "cd").as_str(), "abcd");
        assert_eq!(Str::join(&["a", "", "bc"]).as_str(), "abc");
        assert_eq!(Str::from("").len(), 0);
        assert_eq!(std::mem::size_of::<Str>(), 8);
        assert_eq!(std::mem::size_of::<Option<Str>>(), 8);
    }

    #[test]
    fn equal_by_text_and_hash_kept() {
        let a = Str::from("key");
        let b = Str::from(String::from("key"));
        assert_eq!(a, b);
        assert_eq!(a.hash32(), b.hash32());
        assert_eq!(a.hash32(), text_hash("key"));
        assert_ne!(a, Str::from("kez"));
    }
}
