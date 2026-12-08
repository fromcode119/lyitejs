//! ICU's dictionary break engines (`dictbe.cpp`), for the runs of characters the word rules leave to a dictionary:
//! Thai, Lao, Burmese and Khmer divided into the words of `brkitr/*dict.dict` (`PossibleWord`), Chinese and Japanese
//! into those of `cjdict.dict` by the least cost (`CjkBreakEngine`). The dictionaries are ICU's string tries
//! (`bytestrie.cpp`, `ucharstrie.cpp`), read where they lie in the data file.

use super::icu_brk::{body, cur32, next32, prev32};
use super::normalize::{ccc, decompose, normalize, Form};
use std::sync::OnceLock;

/// `Script=Thai`.
const THAI: &[(u32, u32)] = &[(0xe01, 0xe3a), (0xe40, 0xe5b)];
/// `Script=Lao`.
const LAO: &[(u32, u32)] = &[
    (0xe81, 0xe82),
    (0xe84, 0xe84),
    (0xe86, 0xe8a),
    (0xe8c, 0xea3),
    (0xea5, 0xea5),
    (0xea7, 0xebd),
    (0xec0, 0xec4),
    (0xec6, 0xec6),
    (0xec8, 0xece),
    (0xed0, 0xed9),
    (0xedc, 0xedf),
];
/// `Script=Myanmar`.
const MYANMAR: &[(u32, u32)] = &[(0x1000, 0x109f), (0xa9e0, 0xa9fe), (0xaa60, 0xaa7f), (0x116d0, 0x116e3)];
/// `Script=Khmer`.
const KHMER: &[(u32, u32)] = &[(0x1780, 0x17dd), (0x17e0, 0x17e9), (0x17f0, 0x17f9), (0x19e0, 0x19ff)];
/// `General_Category=Mark` in those four scripts.
const MARKS: &[(u32, u32)] = &[
    (0xe31, 0xe31),
    (0xe34, 0xe3a),
    (0xe47, 0xe4e),
    (0xeb1, 0xeb1),
    (0xeb4, 0xebc),
    (0xec8, 0xece),
    (0x102b, 0x103e),
    (0x1056, 0x1059),
    (0x105e, 0x1060),
    (0x1062, 0x1064),
    (0x1067, 0x106d),
    (0x1071, 0x1074),
    (0x1082, 0x108d),
    (0x108f, 0x108f),
    (0x109a, 0x109d),
    (0x17b4, 0x17d3),
    (0x17dd, 0x17dd),
    (0xa9e5, 0xa9e5),
    (0xaa7b, 0xaa7d),
];
/// `[[:Han:][:Hiragana:][:Katakana:]\u30fc\uff70\uff9e\uff9f]`: what the Chinese and Japanese engine divides.
const KANA_KANJI: &[(u32, u32)] = &[
    (0x2e80, 0x2e99),
    (0x2e9b, 0x2ef3),
    (0x2f00, 0x2fd5),
    (0x3005, 0x3005),
    (0x3007, 0x3007),
    (0x3021, 0x3029),
    (0x3038, 0x303b),
    (0x3041, 0x3096),
    (0x309d, 0x309f),
    (0x30a1, 0x30fa),
    (0x30fc, 0x30ff),
    (0x31f0, 0x31ff),
    (0x32d0, 0x32fe),
    (0x3300, 0x3357),
    (0x3400, 0x4dbf),
    (0x4e00, 0x9fff),
    (0xf900, 0xfa6d),
    (0xfa70, 0xfad9),
    (0xff66, 0xff9f),
    (0x16fe2, 0x16fe3),
    (0x16ff0, 0x16ff6),
    (0x1aff0, 0x1aff3),
    (0x1aff5, 0x1affb),
    (0x1affd, 0x1affe),
    (0x1b000, 0x1b122),
    (0x1b132, 0x1b132),
    (0x1b150, 0x1b152),
    (0x1b155, 0x1b155),
    (0x1b164, 0x1b167),
    (0x1f200, 0x1f200),
    (0x20000, 0x2a6df),
    (0x2a700, 0x2b81d),
    (0x2b820, 0x2cead),
    (0x2ceb0, 0x2ebe0),
    (0x2ebf0, 0x2ee5d),
    (0x2f800, 0x2fa1d),
    (0x30000, 0x3134a),
    (0x31350, 0x33479),
];
/// `Script=Common` among the CJK symbols and forms, where it meets the characters left to a dictionary.
const CJK_COMMON: &[(u32, u32)] = &[
    (0x2ff0, 0x3004),
    (0x3006, 0x3006),
    (0x3008, 0x3020),
    (0x3030, 0x3037),
    (0x303c, 0x303f),
    (0x309b, 0x309c),
    (0x30a0, 0x30a0),
    (0x30fb, 0x30fc),
    (0x3190, 0x319f),
    (0x31c0, 0x31e5),
    (0x31ef, 0x31ef),
    (0x3220, 0x325f),
    (0x327f, 0x32cf),
    (0x32ff, 0x32ff),
    (0x3358, 0x33ff),
    (0xfe30, 0xfe52),
    (0xfe54, 0xfe66),
    (0xfe68, 0xfe6b),
    (0xfeff, 0xfeff),
    (0xff01, 0xff20),
    (0xff3b, 0xff40),
    (0xff5b, 0xff65),
    (0xff70, 0xff70),
    (0xff9e, 0xff9f),
    (0xffe0, 0xffe6),
    (0xffe8, 0xffee),
];

fn within(set: &[(u32, u32)], c: u32) -> bool {
    let i = set.partition_point(|&(_, hi)| hi < c);
    set.get(i).is_some_and(|&(lo, _)| lo <= c)
}

// ---- string tries --------------------------------------------------------------------------------------------

const NO_MATCH: u8 = 0;
const FINAL_VALUE: u8 = 2;

fn has_value(r: u8) -> bool {
    r >= 2
}

/// `BytesTrie`, for the dictionaries of single-byte characters.
struct Bytes<'a> {
    b: &'a [u8],
    pos: Option<usize>,
    remaining: i32,
}

impl Bytes<'_> {
    fn at(&self, i: usize) -> i32 {
        self.b.get(i).copied().unwrap_or(0) as i32
    }

    fn read_value(&self, pos: usize, lead: i32) -> i32 {
        let a = |i: usize| self.at(pos + i);
        if lead < 0x51 {
            lead - 0x10
        } else if lead < 0x6c {
            ((lead - 0x51) << 8) | a(0)
        } else if lead < 0x7e {
            ((lead - 0x6c) << 16) | (a(0) << 8) | a(1)
        } else if lead == 0x7e {
            (a(0) << 16) | (a(1) << 8) | a(2)
        } else {
            (a(0) << 24) | (a(1) << 16) | (a(2) << 8) | a(3)
        }
    }

    fn skip_value_lead(pos: usize, lead: i32) -> usize {
        if lead >= 0x51 << 1 {
            if lead < 0x6c << 1 {
                return pos + 1;
            } else if lead < 0x7e << 1 {
                return pos + 2;
            }
            return pos + 3 + ((lead >> 1) & 1) as usize;
        }
        pos
    }

    fn skip_value(&self, pos: usize) -> usize {
        Self::skip_value_lead(pos + 1, self.at(pos))
    }

    fn jump_by_delta(&self, mut pos: usize) -> usize {
        let mut delta = self.at(pos);
        pos += 1;
        let a = |i: usize| self.at(pos + i);
        if delta < 0xc0 {
        } else if delta < 0xf0 {
            delta = ((delta - 0xc0) << 8) | a(0);
            pos += 1;
        } else if delta < 0xfe {
            delta = ((delta - 0xf0) << 16) | (a(0) << 8) | a(1);
            pos += 2;
        } else if delta == 0xfe {
            delta = (a(0) << 16) | (a(1) << 8) | a(2);
            pos += 3;
        } else {
            delta = (a(0) << 24) | (a(1) << 16) | (a(2) << 8) | a(3);
            pos += 4;
        }
        pos + delta as usize
    }

    fn skip_delta(&self, pos: usize) -> usize {
        let delta = self.at(pos);
        let pos = pos + 1;
        if delta >= 0xc0 {
            if delta < 0xf0 {
                return pos + 1;
            } else if delta < 0xfe {
                return pos + 2;
            }
            return pos + 3 + (delta & 1) as usize;
        }
        pos
    }

    fn value_result(node: i32) -> u8 {
        3 - (node & 1) as u8
    }

    fn stop(&mut self) -> u8 {
        self.pos = None;
        NO_MATCH
    }

    fn branch_next(&mut self, mut pos: usize, mut length: i32, input: i32) -> u8 {
        if length == 0 {
            length = self.at(pos);
            pos += 1;
        }
        length += 1;
        while length > 5 {
            let b = self.at(pos);
            pos += 1;
            if input < b {
                length >>= 1;
                pos = self.jump_by_delta(pos);
            } else {
                length -= length >> 1;
                pos = self.skip_delta(pos);
            }
        }
        loop {
            let b = self.at(pos);
            pos += 1;
            if input == b {
                let mut node = self.at(pos);
                let result = if node & 1 != 0 {
                    FINAL_VALUE
                } else {
                    pos += 1;
                    let delta = self.read_value(pos, node >> 1);
                    pos = Self::skip_value_lead(pos, node);
                    pos += delta as usize;
                    node = self.at(pos);
                    if node >= 0x20 {
                        Self::value_result(node)
                    } else {
                        1
                    }
                };
                self.pos = Some(pos);
                return result;
            }
            length -= 1;
            pos = self.skip_value(pos);
            if length <= 1 {
                break;
            }
        }
        let b = self.at(pos);
        pos += 1;
        if input == b {
            self.pos = Some(pos);
            let node = self.at(pos);
            if node >= 0x20 {
                Self::value_result(node)
            } else {
                1
            }
        } else {
            self.stop()
        }
    }

    fn next_impl(&mut self, mut pos: usize, input: i32) -> u8 {
        loop {
            let node = self.at(pos);
            pos += 1;
            if node < 0x10 {
                return self.branch_next(pos, node, input);
            } else if node < 0x20 {
                let length = node - 0x10;
                let b = self.at(pos);
                pos += 1;
                if input != b {
                    break;
                }
                self.remaining = length - 1;
                self.pos = Some(pos);
                let n = self.at(pos);
                return if length - 1 < 0 && n >= 0x20 {
                    Self::value_result(n)
                } else {
                    1
                };
            } else if node & 1 != 0 {
                break;
            } else {
                pos = Self::skip_value_lead(pos, node);
            }
        }
        self.stop()
    }

    fn first(&mut self, input: i32) -> u8 {
        self.remaining = -1;
        let input = if input < 0 { input + 0x100 } else { input };
        self.next_impl(0, input)
    }

    fn next(&mut self, input: i32) -> u8 {
        let Some(mut pos) = self.pos else {
            return NO_MATCH;
        };
        let input = if input < 0 { input + 0x100 } else { input };
        let length = self.remaining;
        if length >= 0 {
            let b = self.at(pos);
            pos += 1;
            if input != b {
                return self.stop();
            }
            self.remaining = length - 1;
            self.pos = Some(pos);
            let n = self.at(pos);
            return if length - 1 < 0 && n >= 0x20 {
                Self::value_result(n)
            } else {
                1
            };
        }
        self.next_impl(pos, input)
    }

    fn value(&self) -> i32 {
        let pos = self.pos.unwrap_or(0);
        self.read_value(pos + 1, self.at(pos) >> 1)
    }
}

/// `UCharsTrie`, for the dictionary of Chinese and Japanese words, with their costs.
struct Units<'a> {
    b: &'a [u8],
    pos: Option<usize>,
    remaining: i32,
}

impl Units<'_> {
    fn at(&self, i: usize) -> i32 {
        self.b
            .get(2 * i..2 * i + 2)
            .map_or(0, |x| u16::from_le_bytes([x[0], x[1]]) as i32)
    }

    fn read_value(&self, pos: usize, lead: i32) -> i32 {
        if lead < 0x4000 {
            lead
        } else if lead < 0x7fff {
            ((lead - 0x4000) << 16) | self.at(pos)
        } else {
            (self.at(pos) << 16) | self.at(pos + 1)
        }
    }

    fn skip_value_lead(pos: usize, lead: i32) -> usize {
        if lead >= 0x4000 {
            if lead < 0x7fff {
                return pos + 1;
            }
            return pos + 2;
        }
        pos
    }

    fn read_node_value(&self, pos: usize, lead: i32) -> i32 {
        if lead < 0x4040 {
            (lead >> 6) - 1
        } else if lead < 0x7fc0 {
            (((lead & 0x7fc0) - 0x4040) << 10) | self.at(pos)
        } else {
            (self.at(pos) << 16) | self.at(pos + 1)
        }
    }

    fn skip_node_value(pos: usize, lead: i32) -> usize {
        if lead >= 0x4040 {
            if lead < 0x7fc0 {
                return pos + 1;
            }
            return pos + 2;
        }
        pos
    }

    fn jump_by_delta(&self, mut pos: usize) -> usize {
        let mut delta = self.at(pos);
        pos += 1;
        if delta >= 0xfc00 {
            if delta == 0xffff {
                delta = (self.at(pos) << 16) | self.at(pos + 1);
                pos += 2;
            } else {
                delta = ((delta - 0xfc00) << 16) | self.at(pos);
                pos += 1;
            }
        }
        pos + delta as usize
    }

    fn skip_delta(&self, pos: usize) -> usize {
        let delta = self.at(pos);
        let pos = pos + 1;
        if delta >= 0xfc00 {
            if delta == 0xffff {
                return pos + 2;
            }
            return pos + 1;
        }
        pos
    }

    fn value_result(node: i32) -> u8 {
        3 - (node >> 15) as u8
    }

    fn stop(&mut self) -> u8 {
        self.pos = None;
        NO_MATCH
    }

    fn branch_next(&mut self, mut pos: usize, mut length: i32, input: i32) -> u8 {
        if length == 0 {
            length = self.at(pos);
            pos += 1;
        }
        length += 1;
        while length > 5 {
            let u = self.at(pos);
            pos += 1;
            if input < u {
                length >>= 1;
                pos = self.jump_by_delta(pos);
            } else {
                length -= length >> 1;
                pos = self.skip_delta(pos);
            }
        }
        loop {
            let u = self.at(pos);
            pos += 1;
            if input == u {
                let mut node = self.at(pos);
                let result = if node & 0x8000 != 0 {
                    FINAL_VALUE
                } else {
                    pos += 1;
                    let delta = self.read_value(pos, node);
                    pos = Self::skip_value_lead(pos, node);
                    pos += delta as usize;
                    node = self.at(pos);
                    if node >= 0x40 {
                        Self::value_result(node)
                    } else {
                        1
                    }
                };
                self.pos = Some(pos);
                return result;
            }
            length -= 1;
            let lead = self.at(pos);
            pos = Self::skip_value_lead(pos + 1, lead & 0x7fff);
            if length <= 1 {
                break;
            }
        }
        let u = self.at(pos);
        pos += 1;
        if input == u {
            self.pos = Some(pos);
            let node = self.at(pos);
            if node >= 0x40 {
                Self::value_result(node)
            } else {
                1
            }
        } else {
            self.stop()
        }
    }

    fn next_impl(&mut self, mut pos: usize, input: i32) -> u8 {
        let mut node = self.at(pos);
        pos += 1;
        loop {
            if node < 0x30 {
                return self.branch_next(pos, node, input);
            } else if node < 0x40 {
                let length = node - 0x30;
                let u = self.at(pos);
                pos += 1;
                if input != u {
                    break;
                }
                self.remaining = length - 1;
                self.pos = Some(pos);
                let n = self.at(pos);
                return if length - 1 < 0 && n >= 0x40 {
                    Self::value_result(n)
                } else {
                    1
                };
            } else if node & 0x8000 != 0 {
                break;
            } else {
                pos = Self::skip_node_value(pos, node);
                node &= 0x3f;
            }
        }
        self.stop()
    }

    fn first(&mut self, input: i32) -> u8 {
        self.remaining = -1;
        self.next_impl(0, input)
    }

    fn next(&mut self, input: i32) -> u8 {
        let Some(mut pos) = self.pos else {
            return NO_MATCH;
        };
        let length = self.remaining;
        if length >= 0 {
            let u = self.at(pos);
            pos += 1;
            if input != u {
                return self.stop();
            }
            self.remaining = length - 1;
            self.pos = Some(pos);
            let n = self.at(pos);
            return if length - 1 < 0 && n >= 0x40 {
                Self::value_result(n)
            } else {
                1
            };
        }
        self.next_impl(pos, input)
    }

    fn value(&self) -> i32 {
        let pos = self.pos.unwrap_or(0);
        let lead = self.at(pos);
        if lead & 0x8000 != 0 {
            self.read_value(pos + 1, lead & 0x7fff)
        } else {
            self.read_node_value(pos + 1, lead)
        }
    }
}

/// A dictionary: its trie, and for a byte trie the offset its characters are moved by.
struct Dictionary {
    trie: &'static [u8],
    bytes: Option<i32>,
}

/// What `DictionaryMatcher::matches` finds at an index: each word's length in code units and in code points, and
/// its value, and how many code points matched a word's beginning.
struct Matches {
    units: Vec<usize>,
    points: Vec<usize>,
    values: Vec<i32>,
    prefix: usize,
}

impl Dictionary {
    fn open(name: &str) -> Option<Dictionary> {
        let bytes = super::icu_data::get(&format!("brkitr/{name}")).ok()??;
        let d = body(bytes)?;
        let ix = |i: usize| {
            d.get(4 * i..4 * i + 4)
                .map(|x| i32::from_le_bytes([x[0], x[1], x[2], x[3]]))
        };
        let (offset, end, kind, transform) = (ix(0)? as usize, ix(3)? as usize, ix(4)?, ix(5)?);
        Some(Dictionary {
            trie: d.get(offset..end)?,
            bytes: (kind & 7 == 0).then_some(transform),
        })
    }

    fn transform(transform: i32, c: u32) -> i32 {
        if transform & 0x7f00_0000 != 0x0100_0000 {
            return c as i32;
        }
        match c {
            0x200d => 0xff,
            0x200c => 0xfe,
            _ => {
                let delta = c as i64 - (transform & 0x1f_ffff) as i64;
                if (0..=0xfd).contains(&delta) {
                    delta as i32
                } else {
                    -1
                }
            }
        }
    }

    fn matches(&self, text: &[u16], start: usize, max_length: usize, limit: usize) -> Matches {
        let mut m = Matches {
            units: Vec::new(),
            points: Vec::new(),
            values: Vec::new(),
            prefix: 0,
        };
        let mut bytes = Bytes {
            b: self.trie,
            pos: Some(0),
            remaining: -1,
        };
        let mut units = Units {
            b: self.trie,
            pos: Some(0),
            remaining: -1,
        };
        let mut at = start;
        let mut points = 0;
        while let Some((c, after)) = next32(text, at) {
            at = after;
            let first = points == 0;
            let result = match self.bytes {
                Some(t) => {
                    let b = Self::transform(t, c);
                    if first {
                        bytes.first(b)
                    } else {
                        bytes.next(b)
                    }
                }
                None if first => units.first(c as i32),
                None => units.next(c as i32),
            };
            let matched = at - start;
            points += 1;
            if has_value(result) {
                if m.units.len() < limit {
                    m.values.push(if self.bytes.is_some() {
                        bytes.value()
                    } else {
                        units.value()
                    });
                    m.units.push(matched);
                    m.points.push(points);
                }
                if result == FINAL_VALUE {
                    break;
                }
            } else if result == NO_MATCH {
                break;
            }
            if matched >= max_length {
                break;
            }
        }
        m.prefix = points;
        m
    }
}

/// The dictionary a script's engine divides with: the `dictionaries` of the root `brkitr` bundle.
fn dictionary(script: &str) -> Option<&'static Dictionary> {
    type Opened = Vec<(String, Option<&'static Dictionary>)>;
    static CACHE: OnceLock<std::sync::Mutex<Opened>> = OnceLock::new();
    let cache = CACHE.get_or_init(Default::default);
    let mut list = cache.lock().ok()?;
    if let Some((_, d)) = list.iter().find(|(s, _)| s == script) {
        return *d;
    }
    let d = super::icu_data::lookup("brkitr", "root", &format!("dictionaries/{script}"))
        .ok()
        .flatten()
        .and_then(|r| r.string())
        .and_then(|name| Dictionary::open(&name))
        .map(|d| &*Box::leak(Box::new(d)));
    list.push((script.to_string(), d));
    d
}

// ---- Thai, Lao, Burmese and Khmer -----------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq)]
enum Script {
    Thai,
    Lao,
    Burmese,
    Khmer,
}

/// The characters an engine handles: those of its script the word rules leave to a dictionary (`LineBreak=SA`).
struct Sets<'a> {
    script: Script,
    dict_char: &'a dyn Fn(u32) -> bool,
}

impl Sets<'_> {
    fn word(&self, c: u32) -> bool {
        let table = match self.script {
            Script::Thai => THAI,
            Script::Lao => LAO,
            Script::Burmese => MYANMAR,
            Script::Khmer => KHMER,
        };
        within(table, c) && (self.dict_char)(c)
    }

    fn mark(&self, c: u32) -> bool {
        c == 0x20 || (self.word(c) && within(MARKS, c))
    }

    fn end_word(&self, c: u32) -> bool {
        self.word(c)
            && match self.script {
                Script::Thai => c != 0x0e31 && !(0x0e40..=0x0e44).contains(&c),
                Script::Lao => !(0x0ec0..=0x0ec4).contains(&c),
                Script::Burmese => true,
                Script::Khmer => c != 0x17d2,
            }
    }

    fn begin_word(&self, c: u32) -> bool {
        match self.script {
            Script::Thai => (0x0e01..=0x0e2e).contains(&c) || (0x0e40..=0x0e44).contains(&c),
            Script::Lao => {
                (0x0e81..=0x0eae).contains(&c) || (0x0edc..=0x0edd).contains(&c) || (0x0ec0..=0x0ec4).contains(&c)
            }
            Script::Burmese => (0x1000..=0x102a).contains(&c),
            Script::Khmer => (0x1780..=0x17b3).contains(&c),
        }
    }
}

const LOOKAHEAD: usize = 3;
const ROOT_COMBINE_THRESHOLD: usize = 3;
const PREFIX_COMBINE_THRESHOLD: usize = 3;
const MIN_WORD_SPAN: usize = 4;
const THAI_PAIYANNOI: u32 = 0x0e2f;
const THAI_MAIYAMOK: u32 = 0x0e46;

/// `PossibleWord`: the words of the dictionary that begin at an index, longest first, and which one is chosen.
#[derive(Default, Clone)]
struct Possible {
    count: usize,
    prefix: usize,
    offset: Option<usize>,
    mark: usize,
    current: usize,
    units: Vec<usize>,
    points: Vec<usize>,
}

impl Possible {
    /// The number of words at `*at`, which is left after the longest.
    fn candidates(&mut self, text: &[u16], at: &mut usize, dict: &Dictionary, end: usize) -> usize {
        let start = *at;
        if self.offset != Some(start) {
            self.offset = Some(start);
            let m = dict.matches(text, start, end.saturating_sub(start), 20);
            self.count = m.units.len();
            self.units = m.units;
            self.points = m.points;
            self.prefix = m.prefix;
        }
        if self.count > 0 {
            *at = start + self.units[self.count - 1];
        }
        self.current = self.count.wrapping_sub(1);
        self.mark = self.current;
        self.count
    }

    fn accept_marked(&self, at: &mut usize) -> usize {
        let n = self.units.get(self.mark).copied().unwrap_or(0);
        *at = self.offset.unwrap_or(0) + n;
        n
    }

    fn back_up(&mut self, at: &mut usize) -> bool {
        if self.current > 0 && self.current != usize::MAX {
            self.current -= 1;
            *at = self.offset.unwrap_or(0) + self.units[self.current];
            return true;
        }
        false
    }

    fn mark_current(&mut self) {
        self.mark = self.current;
    }

    fn marked_points(&self) -> usize {
        self.points.get(self.mark).copied().unwrap_or(0)
    }
}

fn move32(text: &[u16], mut at: usize, n: usize) -> usize {
    for _ in 0..n {
        match next32(text, at) {
            Some((_, a)) => at = a,
            None => break,
        }
    }
    at
}

/// `ThaiBreakEngine::divideUpDictionaryRange` and those of Lao, Burmese and Khmer, which differ only in their sets,
/// in Thai's check of the span in code points rather than units, and in Thai's two suffix characters.
fn divide_complex(
    text: &[u16],
    range_start: usize,
    range_end: usize,
    sets: &Sets,
    dict: &Dictionary,
    breaks: &mut Vec<usize>,
) -> i32 {
    let thai = sets.script == Script::Thai;
    if thai {
        if move32(text, range_start, MIN_WORD_SPAN) >= range_end {
            return 0;
        }
    } else if range_end - range_start < MIN_WORD_SPAN {
        return 0;
    }
    let mut words: [Possible; LOOKAHEAD] = Default::default();
    let mut found: i32 = 0;
    let mut at = range_start;
    let w = |n: i32| (n as u32 as usize) % LOOKAHEAD;
    while at < range_end {
        let current = at;
        let mut points = 0;
        let mut units = 0;
        let candidates = words[w(found)].candidates(text, &mut at, dict, range_end);
        if candidates == 1 {
            units = words[w(found)].accept_marked(&mut at);
            points = words[w(found)].marked_points();
            found += 1;
        } else if candidates > 1 {
            'best: {
                if at >= range_end {
                    break 'best;
                }
                loop {
                    if words[w(found + 1)].candidates(text, &mut at, dict, range_end) > 0 {
                        words[w(found)].mark_current();
                        if at >= range_end {
                            break 'best;
                        }
                        loop {
                            if words[w(found + 2)].candidates(text, &mut at, dict, range_end) > 0 {
                                words[w(found)].mark_current();
                                break 'best;
                            }
                            if !words[w(found + 1)].back_up(&mut at) {
                                break;
                            }
                        }
                    }
                    if !words[w(found)].back_up(&mut at) {
                        break;
                    }
                }
            }
            units = words[w(found)].accept_marked(&mut at);
            points = words[w(found)].marked_points();
            found += 1;
        }
        if at < range_end && points < ROOT_COMBINE_THRESHOLD {
            if words[w(found)].candidates(text, &mut at, dict, range_end) == 0
                && (units == 0 || words[w(found)].prefix < PREFIX_COMBINE_THRESHOLD)
            {
                // Look for a plausible word boundary.
                let mut remaining = range_end as i64 - (current + units) as i64;
                let mut chars = 0;
                loop {
                    let before = at;
                    let (pc, after) = next32(text, at).unwrap_or((u32::MAX, at));
                    at = after;
                    chars += at - before;
                    remaining -= (at - before) as i64;
                    if remaining <= 0 {
                        break;
                    }
                    let uc = cur32(text, at).0;
                    if sets.end_word(pc) && sets.begin_word(uc) {
                        let n = words[w(found + 1)].candidates(text, &mut at, dict, range_end);
                        at = current + units + chars;
                        if n > 0 {
                            break;
                        }
                    }
                }
                if units == 0 {
                    found += 1;
                }
                units += chars;
            } else {
                at = current + units;
            }
        }
        // Never stop before a combining mark.
        while at < range_end && sets.mark(cur32(text, at).0) {
            let before = at;
            at = next32(text, at).map_or(at, |n| n.1);
            units += at - before;
        }
        if thai && at < range_end && units > 0 {
            let none = words[w(found)].candidates(text, &mut at, dict, range_end) == 0;
            let mut uc = cur32(text, at).0;
            if none && (uc == THAI_PAIYANNOI || uc == THAI_MAIYAMOK) {
                if uc == THAI_PAIYANNOI {
                    let (p, back) = prev32(text, at).unwrap_or((u32::MAX, at));
                    at = back;
                    if p != THAI_PAIYANNOI && p != THAI_MAIYAMOK {
                        at = next32(text, at).map_or(at, |n| n.1);
                        let paiyannoi = at;
                        at = next32(text, at).map_or(at, |n| n.1);
                        units += at - paiyannoi;
                        uc = cur32(text, at).0;
                    } else {
                        at = next32(text, at).map_or(at, |n| n.1);
                    }
                }
                if uc == THAI_MAIYAMOK {
                    let (p, back) = prev32(text, at).unwrap_or((u32::MAX, at));
                    at = back;
                    if p != THAI_MAIYAMOK {
                        at = next32(text, at).map_or(at, |n| n.1);
                        let maiyamok = at;
                        at = next32(text, at).map_or(at, |n| n.1);
                        units += at - maiyamok;
                    } else {
                        at = next32(text, at).map_or(at, |n| n.1);
                    }
                }
            } else {
                at = current + units;
            }
        }
        if units > 0 {
            breaks.push(current + units);
        }
    }
    if breaks.last().is_some_and(|&b| b >= range_end) {
        breaks.pop();
        found -= 1;
    }
    found
}

// ---- Chinese and Japanese -------------------------------------------------------------------------------------

/// Whether NFKC can compose `c` with a character before it.
fn combines_back(c: u32) -> bool {
    static SECONDS: OnceLock<Vec<u32>> = OnceLock::new();
    let seconds = SECONDS.get_or_init(|| {
        let mut v: Vec<u32> = super::normalize_data::COMPOSE.iter().map(|&(_, b, _)| b).collect();
        v.sort_unstable();
        v.dedup();
        v
    });
    (0x1161..=0x1175).contains(&c) || (0x11a8..=0x11c2).contains(&c) || seconds.binary_search(&c).is_ok()
}

/// `Normalizer2::hasBoundaryBefore` for NFKC.
fn nfkc_boundary_before(c: u32) -> bool {
    let mut d = Vec::new();
    decompose(c, true, &mut d);
    d.first().is_some_and(|&f| ccc(f) == 0 && !combines_back(f))
}

fn is_katakana(c: u32) -> bool {
    ((0x30a1..=0x30fe).contains(&c) && c != 0x30fb) || (0xff66..=0xff9f).contains(&c)
}

fn katakana_cost(length: usize) -> u32 {
    const COST: [u32; 9] = [8192, 984, 408, 240, 204, 252, 300, 372, 480];
    COST.get(length).copied().unwrap_or(8192)
}

fn units_of(s: &str) -> Vec<u16> {
    s.encode_utf16().collect()
}

/// `CjkBreakEngine::divideUpDictionaryRange`: the words of least cost, on the text in NFKC.
fn divide_cj(text: &[u16], range_start: usize, range_end: usize, dict: &Dictionary, breaks: &mut Vec<usize>) -> i32 {
    if range_start >= range_end {
        return 0;
    }
    let mut input: Vec<u16> = text[range_start..range_end].to_vec();
    // map[i]: the index in the text of the unit (later, code point) i of `input`.
    let mut map: Option<Vec<usize>> = None;
    let original = String::from_utf16_lossy(&input);
    let normalized =
        String::from_utf16(&input).is_ok() && matches!(normalize(&original, Form::Nfkc, usize::MAX), Ok(None));
    if !normalized {
        let mut out: Vec<u16> = Vec::new();
        let mut out_map: Vec<usize> = Vec::new();
        let mut i = 0;
        while i < input.len() {
            let fragment_start = i;
            let (mut c, mut after) = next32(&input, i).unwrap_or((0, i + 1));
            let mut fragment: Vec<u16> = Vec::new();
            loop {
                fragment.extend(char::from_u32(c).map_or_else(|| vec![c as u16], |ch| units_of(&ch.to_string())));
                i = after;
                if i >= input.len() {
                    break;
                }
                (c, after) = next32(&input, i).unwrap_or((0, i + 1));
                if nfkc_boundary_before(c) {
                    break;
                }
            }
            let s = String::from_utf16_lossy(&fragment);
            match normalize(&s, Form::Nfkc, usize::MAX) {
                Ok(Some(n)) => out.extend(units_of(&n)),
                _ => out.extend_from_slice(&fragment),
            }
            while out_map.len() < out.len() {
                out_map.push(fragment_start + range_start);
            }
        }
        out_map.push(range_end);
        input = out;
        map = Some(out_map);
    }
    let points: Vec<(u32, usize)> = {
        let mut v = Vec::new();
        let mut i = 0;
        while let Some((c, a)) = next32(&input, i) {
            v.push((c, i));
            i = a;
        }
        v
    };
    let n = points.len();
    if n != input.len() {
        // Supplementary characters: positions are counted in code points from here.
        let mut by_point = Vec::with_capacity(n + 1);
        for &(_, unit) in points.iter().chain(std::iter::once(&(0, input.len()))) {
            by_point.push(match &map {
                Some(m) => m[unit],
                None => unit + range_start,
            });
        }
        map = Some(by_point);
    }
    let mut best = vec![u32::MAX; n + 1];
    best[0] = 0;
    let mut prev: Vec<i64> = vec![-1; n + 1];
    let mut prev_katakana = false;
    for i in 0..n {
        let ix = points[i].1;
        if best[i] == u32::MAX {
            continue;
        }
        let m = dict.matches(&input, ix, 20, n);
        let mut lengths = m.points;
        let mut values = m.values;
        let c = points[i].0;
        if (lengths.is_empty() || lengths[0] != 1) && !(0xac00..=0xd7a3).contains(&c) {
            values.push(255);
            lengths.push(1);
        }
        for (len, value) in lengths.iter().zip(&values) {
            let cost = best[i].wrapping_add(*value as u32);
            let to = i + len;
            if to <= n && cost < best[to] {
                best[to] = cost;
                prev[to] = i as i64;
            }
        }
        let katakana = is_katakana(c);
        if !prev_katakana && katakana {
            let mut run = 1;
            let mut j = i + 1;
            while j < n && run < 20 && is_katakana(points[j].0) {
                j += 1;
                run += 1;
            }
            if run < 20 {
                let cost = best[i].wrapping_add(katakana_cost(run));
                if cost < best[i + run] {
                    best[i + run] = cost;
                    prev[i + run] = i as i64;
                }
            }
        }
        prev_katakana = katakana;
    }
    let mut tentative: Vec<usize> = Vec::new();
    if best[n] == u32::MAX {
        tentative.push(n);
    } else {
        let mut i = n as i64;
        while i > 0 {
            tentative.push(i as usize);
            i = prev[i as usize];
        }
    }
    if breaks.last().is_none_or(|&b| b < range_start) {
        tentative.push(0);
    }
    let mut count = 0;
    let mut last: Option<usize> = None;
    for &p in tentative.iter().rev() {
        let at = match &map {
            Some(m) => m[p],
            None => p + range_start,
        };
        if last.is_none_or(|l| at > l) && at != range_start {
            breaks.push(at);
            count += 1;
        }
        last = Some(at);
    }
    if breaks.last() == Some(&range_end) {
        breaks.pop();
        count -= 1;
    }
    count
}

/// `LanguageBreakEngine::findBreaks` for the engine of `c`: the breaks of the run of characters it handles that
/// starts at `at`, added to `breaks`; the index after that run and the count ICU's engine gives back.
/// `dict_char` tells the characters the word rules leave to a dictionary.
pub fn find_breaks(
    text: &[u16],
    at: usize,
    end: usize,
    c: u32,
    dict_char: &dyn Fn(u32) -> bool,
    breaks: &mut Vec<usize>,
) -> (usize, i32) {
    let script = [
        (Script::Thai, "Thai"),
        (Script::Lao, "Laoo"),
        (Script::Burmese, "Mymr"),
        (Script::Khmer, "Khmr"),
    ]
    .into_iter()
    .find(|(s, _)| Sets { script: *s, dict_char }.word(c));
    let span = |member: &dyn Fn(u32) -> bool| {
        let mut i = at;
        while i < end && member(cur32(text, i).0) {
            i = next32(text, i).map_or(end, |n| n.1);
        }
        i
    };
    if let Some((script, name)) = script {
        let sets = Sets { script, dict_char };
        let to = span(&|c| sets.word(c));
        let found = dictionary(name).map_or(0, |d| divide_complex(text, at, to, &sets, d, breaks));
        return (to, found);
    }
    if within(KANA_KANJI, c) {
        let to = span(&|c| within(KANA_KANJI, c));
        // Han, Hiragana and Katakana share one dictionary.
        let found = dictionary("Hani").map_or(0, |d| divide_cj(text, at, to, d, breaks));
        return (to, found);
    }
    // No engine: ICU's UnhandledEngine passes over the characters of the script, breaking nothing. A character of
    // `Script=Common` takes the Common ones with it, even those the Chinese and Japanese engine would divide.
    let to = if within(CJK_COMMON, c) {
        span(&|c| within(CJK_COMMON, c))
    } else {
        span(&|c| dict_char(c) && !within(KANA_KANJI, c) && !within(CJK_COMMON, c))
    };
    (to, 0)
}
