//! ICU's rule-based break iterator, reading the compiled rules of `brkitr/*.brk` from the data file: the code point
//! trie that gives each character its category, the forward state table and the rule status values. Boundaries are
//! found as `RuleBasedBreakIterator::handleNext` finds them, in UTF-16 indexes, and a run of characters the rules
//! leave to a dictionary is divided by the engines of `icu_dict`.

use super::icu_dict;

/// A compiled rule set.
pub struct Rules {
    trie: Trie,
    table: &'static [u8],
    row_len: usize,
    dict_start: u32,
    lookahead: usize,
    flags: u32,
    status: &'static [u8],
}

fn u32_at(b: &[u8], o: usize) -> u32 {
    b.get(o..o + 4)
        .map_or(0, |x| u32::from_le_bytes([x[0], x[1], x[2], x[3]]))
}

fn u16_at(b: &[u8], o: usize) -> u16 {
    b.get(o..o + 2).map_or(0, |x| u16::from_le_bytes([x[0], x[1]]))
}

/// A `.brk` or `.dict` file without ICU's data header.
pub fn body(bytes: &'static [u8]) -> Option<&'static [u8]> {
    bytes.get(u16_at(bytes, 0) as usize..)
}

const ACCEPTING_UNCONDITIONAL: u16 = 1;
const BOF_REQUIRED: u32 = 2;
const EIGHT_BIT_ROWS: u32 = 4;

impl Rules {
    pub fn open(bytes: &'static [u8]) -> Option<Rules> {
        let d = body(bytes)?;
        if u32_at(d, 0) != 0xb1a0 {
            return None;
        }
        let at = |i: usize| u32_at(d, 8 + 4 * i) as usize;
        let (ftable, ftable_len) = (at(2), at(3));
        let (trie, trie_len) = (at(6), at(7));
        let (status, status_len) = (at(10), at(11));
        let t = d.get(ftable..ftable + ftable_len)?;
        Some(Rules {
            trie: Trie::open(d.get(trie..trie + trie_len)?)?,
            row_len: u32_at(t, 4) as usize,
            dict_start: u32_at(t, 8),
            lookahead: u32_at(t, 12) as usize,
            flags: u32_at(t, 16),
            table: t.get(20..)?,
            status: d.get(status..status + status_len)?,
        })
    }

    fn category(&self, c: u32) -> u32 {
        self.trie.get(c)
    }

    /// Field `i` (accepting, lookahead, tags, then the next state of each category) of a state's row.
    fn row(&self, state: usize, i: usize) -> usize {
        let at = state * self.row_len;
        if self.flags & EIGHT_BIT_ROWS != 0 {
            self.table.get(at + i).copied().unwrap_or(0) as usize
        } else {
            u16_at(self.table, at + 2 * i) as usize
        }
    }

    /// The status of a boundary, from the index the state table gives: the last of its values.
    pub fn status(&self, index: usize) -> i32 {
        let count = u32_at(self.status, 4 * index) as usize;
        u32_at(self.status, 4 * (index + count)) as i32
    }

    /// The boundary after `from`, the index of its status, and how many characters of a dictionary category were
    /// passed; `None` at the end of the text.
    fn next(&self, text: &[u16], from: usize) -> Option<(usize, usize, usize)> {
        let (mut c, mut at) = next32(text, from)?;
        let mut look = vec![-1i64; self.lookahead.max(1)];
        let (mut result, mut status, mut dict) = (from, 0usize, 0usize);
        let mut state = 1usize;
        let mut category;
        // 0 run, 1 start, 2 end.
        let mut mode = 0;
        category = 0;
        if self.flags & BOF_REQUIRED != 0 {
            category = 2;
            mode = 1;
        }
        let mut ended = false;
        loop {
            if ended {
                if mode == 2 {
                    break;
                }
                mode = 2;
                category = 1;
            } else if mode == 0 {
                category = self.category(c) as usize;
                if category as u32 >= self.dict_start {
                    dict += 1;
                }
            }
            state = self.row(state, 3 + category);
            let accepting = self.row(state, 0) as u16;
            if accepting == ACCEPTING_UNCONDITIONAL {
                if mode != 1 {
                    result = at;
                }
                status = self.row(state, 2);
            } else if accepting > ACCEPTING_UNCONDITIONAL {
                let found = look.get(accepting as usize).copied().unwrap_or(-1);
                if found >= 0 {
                    return Some((found as usize, self.row(state, 2), dict));
                }
            }
            let rule = self.row(state, 1);
            if rule > ACCEPTING_UNCONDITIONAL as usize {
                if let Some(slot) = look.get_mut(rule) {
                    *slot = at as i64;
                }
            }
            if state == 0 {
                break;
            }
            if mode == 0 {
                match next32(text, at) {
                    Some((n, a)) => {
                        c = n;
                        at = a;
                    }
                    None => ended = true,
                }
            } else if mode == 1 {
                mode = 0;
            }
        }
        if result == from {
            let (_, a) = next32(text, from)?;
            return Some((a, 0, dict));
        }
        Some((result, status, dict))
    }

    /// Every boundary of a text after its start, with its status, dictionary runs divided as ICU divides them.
    pub fn boundaries(&self, text: &[u16], dictionaries: bool) -> Vec<(usize, i32)> {
        let mut out = Vec::new();
        let mut from = 0usize;
        while let Some((to, status, dict)) = self.next(text, from) {
            // `DictionaryCache::populateDictionary`: the breaks inside a range take the status of its end.
            let status = self.status(status);
            if dict > 0 && dictionaries && to - from > 1 {
                for b in self.dictionary_breaks(text, from, to) {
                    if b > from && b < to {
                        out.push((b, status));
                    }
                }
            }
            out.push((to, status));
            from = to;
        }
        out
    }

    /// `DictionaryCache::populateDictionary`: each run of dictionary characters in a range, given to the engine of
    /// its first character. ICU keeps the breaks only when the engines count some.
    fn dictionary_breaks(&self, text: &[u16], start: usize, end: usize) -> Vec<usize> {
        let mut breaks: Vec<usize> = Vec::new();
        let dict_char = |c: u32| self.category(c) >= self.dict_start;
        let (mut at, mut found) = (start, 0i32);
        loop {
            while at < end && !dict_char(cur32(text, at).0) {
                at = next32(text, at).map_or(end, |n| n.1);
            }
            if at >= end {
                break;
            }
            let (after, n) = icu_dict::find_breaks(text, at, end, cur32(text, at).0, &dict_char, &mut breaks);
            found = found.wrapping_add(n);
            at = after;
        }
        if found > 0 {
            breaks
        } else {
            Vec::new()
        }
    }
}

/// The code point at a UTF-16 index and the index after it; a lone surrogate is itself.
pub fn next32(text: &[u16], at: usize) -> Option<(u32, usize)> {
    let u = *text.get(at)? as u32;
    if (0xd800..0xdc00).contains(&u) {
        if let Some(&l) = text.get(at + 1) {
            if (0xdc00..0xe000).contains(&l) {
                return Some((0x10000 + ((u - 0xd800) << 10) + (l as u32 - 0xdc00), at + 2));
            }
        }
    }
    Some((u, at + 1))
}

/// `utext_current32`: the code point at an index, or U+FFFF-like sentinel past the end (`u32::MAX`).
pub fn cur32(text: &[u16], at: usize) -> (u32, usize) {
    next32(text, at).unwrap_or((u32::MAX, at))
}

/// The code point before an index and the index where it starts.
pub fn prev32(text: &[u16], at: usize) -> Option<(u32, usize)> {
    if at == 0 {
        return None;
    }
    let l = *text.get(at - 1)? as u32;
    if (0xdc00..0xe000).contains(&l) && at >= 2 {
        let u = text[at - 2] as u32;
        if (0xd800..0xdc00).contains(&u) {
            return Some((0x10000 + ((u - 0xd800) << 10) + (l - 0xdc00), at - 2));
        }
    }
    Some((l, at - 1))
}

/// ICU's `UCPTrie` (`ucptrie.cpp`), fast or small, with 8-, 16- or 32-bit values.
pub struct Trie {
    index: &'static [u8],
    data: &'static [u8],
    width: u16,
    fast: bool,
    data_length: usize,
    high_start: u32,
}

impl Trie {
    pub fn open(b: &'static [u8]) -> Option<Trie> {
        if u32_at(b, 0) != 0x5472_6933 {
            return None;
        }
        let options = u16_at(b, 4);
        let index_length = u16_at(b, 6) as usize;
        let data_length = (((options & 0xf000) as usize) << 4) | u16_at(b, 8) as usize;
        let high_start = (u16_at(b, 14) as u32) << 9;
        let width = options & 7;
        let index = b.get(16..16 + 2 * index_length)?;
        let bytes = match width {
            0 => 2,
            1 => 4,
            _ => 1,
        };
        let data = b.get(16 + 2 * index_length..16 + 2 * index_length + bytes * data_length)?;
        Some(Trie {
            index,
            data,
            width,
            fast: (options >> 6) & 3 == 0,
            data_length,
            high_start,
        })
    }

    fn ix(&self, i: usize) -> usize {
        u16_at(self.index, 2 * i) as usize
    }

    fn small_index(&self, c: u32) -> usize {
        let mut i1 = (c >> 14) as usize;
        i1 += if self.fast { 1024 - 4 } else { 64 };
        let mut i3_block = self.ix(self.ix(i1) + ((c >> 9) & 31) as usize);
        let mut i3 = ((c >> 4) & 31) as usize;
        let data_block = if i3_block & 0x8000 == 0 {
            self.ix(i3_block + i3)
        } else {
            i3_block = (i3_block & 0x7fff) + (i3 & !7) + (i3 >> 3);
            i3 &= 7;
            let high = (self.ix(i3_block) << (2 + 2 * i3)) & 0x30000;
            high | self.ix(i3_block + 1 + i3)
        };
        data_block + (c & 15) as usize
    }

    pub fn get(&self, c: u32) -> u32 {
        let fast_max = if self.fast { 0xffff } else { 0xfff };
        let i = if c <= fast_max {
            self.ix((c >> 6) as usize) + (c & 63) as usize
        } else if c <= 0x10ffff {
            if c >= self.high_start {
                self.data_length - 2
            } else {
                self.small_index(c)
            }
        } else {
            self.data_length - 1
        };
        match self.width {
            0 => u16_at(self.data, 2 * i) as u32,
            1 => u32_at(self.data, 4 * i),
            _ => self.data.get(i).copied().unwrap_or(0) as u32,
        }
    }
}
