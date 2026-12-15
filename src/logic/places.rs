//! Where UTF-16 positions of a text are in its bytes.
//!
//! A program counts a string in UTF-16 units and the text is held as UTF-8, so every position a search takes or gives
//! is counted through the text. A loop that finds one tag of a page after another would count the whole page again for
//! each: the last position asked for in a long text is kept, and the next one is counted from there.

use super::jstr::Str;

/// A text shorter than this is counted from its start: that is no slower than looking it up.
const SHORT: usize = 256;
/// How many texts are remembered: a loop over one text often searches in a few others.
const KEPT: usize = 4;
/// How many bytes are counted at once.
const BLOCK: usize = 64;

/// How many UTF-16 units the characters that start in `bytes` are.
#[inline]
fn units_in(bytes: &[u8]) -> usize {
    // Counted from the bytes without decoding: every byte that starts a character is one unit, and a character of
    // four bytes is two (a surrogate pair). The loop has no branches, so it runs many bytes at a time.
    bytes
        .iter()
        .map(|&b| usize::from(b & 0xc0 != 0x80) + usize::from(b >= 0xf0))
        .sum()
}

/// The UTF-16 index of byte `byte` of `s`.
pub fn utf16_index(s: &str, byte: usize) -> usize {
    units_in(&s.as_bytes()[..byte])
}

/// A character's first byte and its UTF-16 index.
type Place = (usize, usize);

/// The first character at or after `from` that starts at UTF-16 index `unit` or after it, or the end of the text.
fn forward(s: &str, from: Place, unit: usize) -> Place {
    let bytes = s.as_bytes();
    let (mut at, mut units) = from;
    while let Some(block) = bytes.get(at..at + BLOCK) {
        let next = units + units_in(block);
        if next > unit {
            break;
        }
        (at, units) = (at + BLOCK, next);
    }
    // A block may end inside a character, whose units were counted at its first byte.
    while at < bytes.len() && !s.is_char_boundary(at) {
        at += 1;
    }
    for c in s[at..].chars() {
        if units >= unit {
            break;
        }
        (at, units) = (at + c.len_utf8(), units + c.len_utf16());
    }
    (at, units)
}

/// A text and the last position asked for in it.
struct Kept {
    text: Str,
    /// The text's length in units.
    units: usize,
    last: Place,
}

/// The texts positions were last asked for in.
#[derive(Default)]
pub struct Places(Vec<Kept>);

impl Places {
    /// The text as it is kept, the one used last at the end.
    fn kept(&mut self, s: &Str) -> &mut Kept {
        let kept = match self.0.iter().position(|k| Str::ptr_eq(&k.text, s)) {
            Some(at) => self.0.remove(at),
            None => {
                if self.0.len() == KEPT {
                    self.0.remove(0);
                }
                Kept {
                    text: s.clone(),
                    units: utf16_index(s, s.len()),
                    last: (0, 0),
                }
            }
        };
        self.0.push(kept);
        self.0.last_mut().expect("the text just kept")
    }

    /// The text's length in UTF-16 units.
    pub fn len(&mut self, s: &Str) -> usize {
        if s.len() < SHORT {
            return utf16_index(s, s.len());
        }
        self.kept(s).units
    }

    /// The UTF-16 index of byte `byte` of `s`, where a character starts or the text ends.
    pub fn unit_at(&mut self, s: &Str, byte: usize) -> usize {
        if s.len() < SHORT {
            return utf16_index(s, byte);
        }
        let k = self.kept(s);
        let (at, units) = k.last;
        let unit = if byte >= at {
            units + units_in(&s.as_bytes()[at..byte])
        } else if byte >= at / 2 {
            units - units_in(&s.as_bytes()[byte..at])
        } else {
            utf16_index(s, byte)
        };
        k.last = (byte, unit);
        unit
    }

    /// The byte of `s` where UTF-16 index `unit` is, or the next character's when it falls inside a surrogate pair.
    pub fn byte_at(&mut self, s: &Str, unit: usize) -> usize {
        if s.len() < SHORT {
            return forward(s, (0, 0), unit).0;
        }
        let k = self.kept(s);
        let from = if unit >= k.last.1 { k.last } else { (0, 0) };
        k.last = forward(s, from, unit);
        k.last.0
    }

    /// Lets go of the texts.
    pub fn clear(&mut self) {
        self.0.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Texts of characters of one to four bytes, in every order around the blocks' edges.
    fn texts() -> Vec<Str> {
        let mut out = vec![Str::from(""), Str::from("a"), Str::from("é😀я")];
        for lead in 0..5 {
            let mut t = "x".repeat(lead);
            for i in 0..140 {
                t.push_str(["a", "я", "€", "😀", "<b>"][(i * 7 + i / 5 + lead) % 5]);
            }
            out.push(Str::from(t));
        }
        out.push(Str::from("plain text ".repeat(40)));
        out
    }

    #[test]
    fn every_position_is_the_one_counted_from_the_start_in_whatever_order_it_is_asked_for() {
        for s in texts() {
            let mut places = Places::default();
            let starts: Vec<usize> = s.char_indices().map(|(b, _)| b).chain([s.len()]).collect();
            let units = s.encode_utf16().count();
            assert_eq!(places.len(&s), units);
            let byte_of = |unit: usize| {
                starts
                    .iter()
                    .copied()
                    .find(|&b| s[..b].encode_utf16().count() >= unit)
                    .unwrap_or(s.len())
            };
            for i in 0..starts.len() * 3 {
                let b = starts[(i * 37 + i / 3) % starts.len()];
                assert_eq!(
                    places.unit_at(&s, b),
                    s[..b].encode_utf16().count(),
                    "byte {b} of {:?}",
                    &*s
                );
                let u = (i * 53 + i / 4) % (units + 2);
                assert_eq!(places.byte_at(&s, u), byte_of(u), "unit {u} of {:?}", &*s);
            }
            for u in 0..=units + 1 {
                assert_eq!(places.byte_at(&s, u), byte_of(u), "unit {u} in turn");
            }
        }
    }

    #[test]
    fn only_the_texts_used_last_are_kept() {
        let mut places = Places::default();
        let texts: Vec<Str> = (0..KEPT + 2).map(|i| Str::from(format!("{i}я").repeat(200))).collect();
        for s in &texts {
            places.unit_at(s, 0);
        }
        assert_eq!(places.0.len(), KEPT);
        assert!(Str::ptr_eq(&places.0[KEPT - 1].text, &texts[KEPT + 1]));
        places.clear();
        assert!(places.0.is_empty());
    }
}
