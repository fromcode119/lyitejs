//! Collation as ICU 78.3 does it: the root collation (`coll/ucadata.icu`) and each locale's tailoring
//! (`coll/<locale>.res`), read from ICU's own binary data (`icu_data`), and two strings compared level by level the
//! way `RuleBasedCollator::compare` compares them (`collationiterator.cpp`, `collationcompare.cpp`).
//!
//! Text is compared in NFD, Hangul syllables kept whole, which is what ICU's normalizing iterator gives: canonically
//! equivalent text collates the same.

use super::icu_res::Bundle;
use std::cmp::Ordering;
use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};

// ---- little-endian views of the mapped data --------------------------------------------------------------------

#[derive(Clone, Copy, Default)]
struct U16s(&'static [u8]);
impl U16s {
    fn get(&self, i: usize) -> u16 {
        self.0
            .get(2 * i..2 * i + 2)
            .map_or(0, |b| u16::from_le_bytes([b[0], b[1]]))
    }
    fn len(&self) -> usize {
        self.0.len() / 2
    }
    fn from(&self, i: usize) -> U16s {
        U16s(self.0.get(2 * i..).unwrap_or(&[]))
    }
}

#[derive(Clone, Copy, Default)]
struct U32s(&'static [u8]);
impl U32s {
    fn get(&self, i: usize) -> u32 {
        self.0
            .get(4 * i..4 * i + 4)
            .map_or(0, |b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    }
    fn len(&self) -> usize {
        self.0.len() / 4
    }
}

#[derive(Clone, Copy, Default)]
struct I64s(&'static [u8]);
impl I64s {
    fn get(&self, i: usize) -> i64 {
        self.0
            .get(8 * i..8 * i + 8)
            .map_or(0, |b| i64::from_le_bytes(b.try_into().unwrap_or([0; 8])))
    }
}

// ---- constants (collation.h) -----------------------------------------------------------------------------------

const MERGE_SEPARATOR_PRIMARY: u32 = 0x0200_0000;
const COMMON_SEC_AND_TER_CE: i64 = 0x0500_0500;
const COMMON_SECONDARY_CE: i64 = 0x0500_0000;
const COMMON_TERTIARY_CE: i64 = 0x0500;
const SPECIAL_CE32_LOW_BYTE: u32 = 0xc0;
const FALLBACK_CE32: u32 = SPECIAL_CE32_LOW_BYTE;
const LONG_PRIMARY_CE32_LOW_BYTE: u32 = 0xc1;
const UNASSIGNED_CE32: u32 = 0xffff_ffff;
const NO_CE32: u32 = 1;
const NO_CE_PRIMARY: u32 = 1;
const NO_CE_WEIGHT16: u32 = 0x0100;
const NO_CE: i64 = 0x1_0100_0100;
const FFFD_CE32: u32 = 0xffff_0505 - 0x20000;
const UNASSIGNED_IMPLICIT_BYTE: u32 = 0xfe;

const LONG_PRIMARY_TAG: u32 = 1;
const LONG_SECONDARY_TAG: u32 = 2;
const LATIN_EXPANSION_TAG: u32 = 4;
const EXPANSION32_TAG: u32 = 5;
const EXPANSION_TAG: u32 = 6;
const PREFIX_TAG: u32 = 8;
const CONTRACTION_TAG: u32 = 9;
const DIGIT_TAG: u32 = 10;
const U0000_TAG: u32 = 11;
const HANGUL_TAG: u32 = 12;
const LEAD_SURROGATE_TAG: u32 = 13;
const OFFSET_TAG: u32 = 14;
const IMPLICIT_TAG: u32 = 15;

const CONTRACT_SINGLE_CP_NO_MATCH: u32 = 0x100;
const CONTRACT_NEXT_CCC: u32 = 0x200;
const CONTRACT_TRAILING_CCC: u32 = 0x400;
const HANGUL_NO_SPECIAL_JAMO: u32 = 0x100;
const LEAD_ALL_UNASSIGNED: u32 = 0;
const LEAD_ALL_FALLBACK: u32 = 0x100;
const LEAD_TYPE_MASK: u32 = 0x300;

pub const REORDER_CODE_FIRST: i32 = 0x1000;
const MAX_NUM_SPECIAL_REORDER_CODES: usize = 8;
const REORDER_RESERVED_BEFORE_LATIN: i32 = REORDER_CODE_FIRST + 14;
const REORDER_RESERVED_AFTER_LATIN: i32 = REORDER_RESERVED_BEFORE_LATIN + 1;
const USCRIPT_LATIN: i32 = 25;
const USCRIPT_UNKNOWN: i32 = 103;
const REORDER_CODE_DEFAULT: i32 = -1;

// Settings options (collationsettings.h).
pub const NUMERIC: i32 = 2;
pub const SHIFTED: i32 = 4;
pub const ALTERNATE_MASK: i32 = 0xc;
const MAX_VARIABLE_SHIFT: i32 = 4;
const MAX_VARIABLE_MASK: i32 = 0x70;
pub const UPPER_FIRST: i32 = 0x100;
pub const CASE_FIRST: i32 = 0x200;
pub const CASE_FIRST_AND_UPPER_MASK: i32 = CASE_FIRST | UPPER_FIRST;
pub const CASE_LEVEL: i32 = 0x400;
const BACKWARD_SECONDARY: i32 = 0x800;
pub const STRENGTH_SHIFT: i32 = 12;
pub const STRENGTH_MASK: i32 = 0xf000;
pub const PRIMARY: i32 = 0;
pub const SECONDARY: i32 = 1;
pub const TERTIARY: i32 = 2;

fn is_special(ce32: u32) -> bool {
    (ce32 & 0xff) >= SPECIAL_CE32_LOW_BYTE
}
fn tag(ce32: u32) -> u32 {
    ce32 & 0xf
}
fn has_tag(ce32: u32, t: u32) -> bool {
    is_special(ce32) && tag(ce32) == t
}
fn index_of(ce32: u32) -> usize {
    (ce32 >> 13) as usize
}
fn length_of(ce32: u32) -> usize {
    ((ce32 >> 8) & 31) as usize
}
fn ce_from_simple(ce32: u32) -> i64 {
    (((ce32 & 0xffff_0000) as i64) << 32) | (((ce32 & 0xff00) as i64) << 16) | (((ce32 & 0xff) as i64) << 8)
}
fn ce_from_ce32(ce32: u32) -> i64 {
    let t = ce32 & 0xff;
    if t < SPECIAL_CE32_LOW_BYTE {
        ce_from_simple(ce32)
    } else {
        let ce32 = ce32 - t;
        if (t & 0xf) == LONG_PRIMARY_TAG {
            ((ce32 as i64) << 32) | COMMON_SEC_AND_TER_CE
        } else {
            ce32 as i64
        }
    }
}
fn make_ce(p: u32) -> i64 {
    ((p as i64) << 32) | COMMON_SEC_AND_TER_CE
}
fn inc_three_byte_primary_by_offset(base: u32, compressible: bool, offset: i32) -> u32 {
    let mut offset = offset + ((base >> 8) & 0xff) as i32 - 2;
    let mut primary = (((offset % 254) + 2) as u32) << 8;
    offset /= 254;
    if compressible {
        offset += ((base >> 16) & 0xff) as i32 - 4;
        primary |= (((offset % 251) + 4) as u32) << 16;
        offset /= 251;
    } else {
        offset += ((base >> 16) & 0xff) as i32 - 2;
        primary |= (((offset % 254) + 2) as u32) << 16;
        offset /= 254;
    }
    primary | (base & 0xff00_0000).wrapping_add((offset as u32) << 24)
}
fn unassigned_primary(c: i32) -> u32 {
    let mut c = c + 1;
    let mut primary = 2 + (c % 18) as u32 * 14;
    c /= 18;
    primary |= (2 + (c % 254) as u32) << 8;
    c /= 254;
    primary |= (4 + (c % 251) as u32) << 16;
    primary | (UNASSIGNED_IMPLICIT_BYTE << 24)
}

// ---- UTrie2, 32-bit values (utrie2.h) ---------------------------------------------------------------------------

#[derive(Clone, Copy, Default)]
struct Trie {
    index: U16s,
    data: U32s,
    high_start: i32,
    high_value_index: usize,
}

impl Trie {
    fn read(b: &'static [u8]) -> Option<Trie> {
        let h = U16s(b);
        if b.len() < 16 || u32::from_le_bytes([b[0], b[1], b[2], b[3]]) != 0x5472_6932 || (h.get(2) & 0xf) != 1 {
            return None;
        }
        let index_length = h.get(3) as usize;
        let data_length = (h.get(4) as usize) << 2;
        let index = U16s(b.get(16..16 + 2 * index_length)?);
        let data = U32s(b.get(16 + 2 * index_length..16 + 2 * index_length + 4 * data_length)?);
        Some(Trie {
            index,
            data,
            high_start: (h.get(7) as i32) << 11,
            high_value_index: data_length.saturating_sub(4),
        })
    }

    fn raw(&self, offset: usize, c: u32) -> u32 {
        let i = ((self.index.get(offset + (c >> 5) as usize) as usize) << 2) + (c & 0x1f) as usize;
        self.data.get(i)
    }

    /// The value of a UTF-16 code unit, a lead surrogate read as a unit.
    fn get_unit(&self, c: u32) -> u32 {
        self.raw(0, c)
    }

    fn get(&self, c: i32) -> u32 {
        if c < 0 {
            return 0;
        }
        let c32 = c as u32;
        if c32 < 0xd800 {
            self.raw(0, c32)
        } else if c32 <= 0xffff {
            self.raw(if c32 <= 0xdbff { 0x800 - (0xd800 >> 5) } else { 0 }, c32)
        } else if c32 > 0x10ffff {
            self.data.get(self.high_value_index)
        } else {
            self.get_supplementary(c)
        }
    }

    fn get_supplementary(&self, c: i32) -> u32 {
        if c >= self.high_start {
            return self.data.get(self.high_value_index);
        }
        let c = c as u32;
        let i1 = self.index.get((0x840 - 0x20) + (c >> 11) as usize) as usize;
        let i = ((self.index.get(i1 + ((c >> 5) & 0x3f) as usize) as usize) << 2) + (c & 0x1f) as usize;
        self.data.get(i)
    }
}

// ---- UCharsTrie (ucharstrie.h) ----------------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq)]
enum Step {
    NoMatch,
    NoValue,
    FinalValue,
    IntermediateValue,
}
impl Step {
    fn has_value(self) -> bool {
        matches!(self, Step::FinalValue | Step::IntermediateValue)
    }
    fn has_next(self) -> bool {
        matches!(self, Step::NoValue | Step::IntermediateValue)
    }
}

const K_MIN_LINEAR_MATCH: u16 = 0x30;
const K_MIN_VALUE_LEAD: u16 = 0x40;
const K_NODE_TYPE_MASK: u16 = 0x3f;
const K_VALUE_IS_FINAL: u16 = 0x8000;
const K_MIN_TWO_UNIT_VALUE_LEAD: u16 = 0x4000;
const K_THREE_UNIT_VALUE_LEAD: u16 = 0x7fff;
const K_MIN_TWO_UNIT_NODE_VALUE_LEAD: u16 = 0x4040;
const K_THREE_UNIT_NODE_VALUE_LEAD: u16 = 0x7fc0;
const K_MIN_TWO_UNIT_DELTA_LEAD: u16 = 0xfc00;
const K_THREE_UNIT_DELTA_LEAD: u16 = 0xffff;
const K_MAX_BRANCH_LINEAR_SUB_NODE_LENGTH: i32 = 5;

#[derive(Clone, Copy)]
struct UTrie {
    u: U16s,
    pos: Option<usize>,
    remaining: i32,
}

#[derive(Clone, Copy)]
struct TrieState {
    pos: Option<usize>,
    remaining: i32,
}

fn value_result(node: u16) -> Step {
    if node & K_VALUE_IS_FINAL != 0 {
        Step::FinalValue
    } else {
        Step::IntermediateValue
    }
}

impl UTrie {
    fn new(u: U16s) -> UTrie {
        UTrie {
            u,
            pos: Some(0),
            remaining: -1,
        }
    }
    fn reset(&mut self) {
        self.pos = Some(0);
        self.remaining = -1;
    }
    fn save(&self) -> TrieState {
        TrieState {
            pos: self.pos,
            remaining: self.remaining,
        }
    }
    fn restore(&mut self, s: TrieState) {
        self.pos = s.pos;
        self.remaining = s.remaining;
    }
    fn at(&self, i: usize) -> u16 {
        self.u.get(i)
    }
    fn read_value(&self, pos: usize, lead: u16) -> i32 {
        if lead < K_MIN_TWO_UNIT_VALUE_LEAD {
            lead as i32
        } else if lead < K_THREE_UNIT_VALUE_LEAD {
            (((lead - K_MIN_TWO_UNIT_VALUE_LEAD) as i32) << 16) | self.at(pos) as i32
        } else {
            ((self.at(pos) as i32) << 16) | self.at(pos + 1) as i32
        }
    }
    fn skip_value_lead(pos: usize, lead: u16) -> usize {
        if lead >= K_MIN_TWO_UNIT_VALUE_LEAD {
            if lead < K_THREE_UNIT_VALUE_LEAD {
                pos + 1
            } else {
                pos + 2
            }
        } else {
            pos
        }
    }
    fn skip_value(&self, pos: usize) -> usize {
        let lead = self.at(pos);
        Self::skip_value_lead(pos + 1, lead & 0x7fff)
    }
    fn read_node_value(&self, pos: usize, lead: u16) -> i32 {
        if lead < K_MIN_TWO_UNIT_NODE_VALUE_LEAD {
            ((lead >> 6) as i32) - 1
        } else if lead < K_THREE_UNIT_NODE_VALUE_LEAD {
            ((((lead & 0x7fc0) - K_MIN_TWO_UNIT_NODE_VALUE_LEAD) as i32) << 10) | self.at(pos) as i32
        } else {
            ((self.at(pos) as i32) << 16) | self.at(pos + 1) as i32
        }
    }
    fn skip_node_value(pos: usize, lead: u16) -> usize {
        if lead >= K_MIN_TWO_UNIT_NODE_VALUE_LEAD {
            if lead < K_THREE_UNIT_NODE_VALUE_LEAD {
                pos + 1
            } else {
                pos + 2
            }
        } else {
            pos
        }
    }
    fn jump_by_delta(&self, pos: usize) -> usize {
        let mut pos = pos;
        let mut delta = self.at(pos) as usize;
        pos += 1;
        if delta >= K_MIN_TWO_UNIT_DELTA_LEAD as usize {
            if delta == K_THREE_UNIT_DELTA_LEAD as usize {
                delta = ((self.at(pos) as usize) << 16) | self.at(pos + 1) as usize;
                pos += 2;
            } else {
                delta = ((delta - K_MIN_TWO_UNIT_DELTA_LEAD as usize) << 16) | self.at(pos) as usize;
                pos += 1;
            }
        }
        pos + delta
    }
    fn skip_delta(&self, pos: usize) -> usize {
        let delta = self.at(pos);
        let pos = pos + 1;
        if delta >= K_MIN_TWO_UNIT_DELTA_LEAD {
            if delta == K_THREE_UNIT_DELTA_LEAD {
                pos + 2
            } else {
                pos + 1
            }
        } else {
            pos
        }
    }

    fn value(&self) -> i32 {
        let Some(pos) = self.pos else { return 0 };
        let lead = self.at(pos);
        if lead & K_VALUE_IS_FINAL != 0 {
            self.read_value(pos + 1, lead & 0x7fff)
        } else {
            self.read_node_value(pos + 1, lead)
        }
    }

    fn branch_next(&mut self, mut pos: usize, mut length: i32, unit: u16) -> Step {
        if length == 0 {
            length = self.at(pos) as i32;
            pos += 1;
        }
        length += 1;
        while length > K_MAX_BRANCH_LINEAR_SUB_NODE_LENGTH {
            let u = self.at(pos);
            pos += 1;
            if unit < u {
                length >>= 1;
                pos = self.jump_by_delta(pos);
            } else {
                length -= length >> 1;
                pos = self.skip_delta(pos);
            }
            if pos > self.u.len() {
                break;
            }
        }
        loop {
            let u = self.at(pos);
            pos += 1;
            if unit == u {
                let mut node = self.at(pos);
                let result;
                if node & K_VALUE_IS_FINAL != 0 {
                    result = Step::FinalValue;
                } else {
                    pos += 1;
                    let delta;
                    if node < K_MIN_TWO_UNIT_VALUE_LEAD {
                        delta = node as usize;
                    } else if node < K_THREE_UNIT_VALUE_LEAD {
                        delta = (((node - K_MIN_TWO_UNIT_VALUE_LEAD) as usize) << 16) | self.at(pos) as usize;
                        pos += 1;
                    } else {
                        delta = ((self.at(pos) as usize) << 16) | self.at(pos + 1) as usize;
                        pos += 2;
                    }
                    pos += delta;
                    node = self.at(pos);
                    result = if node >= K_MIN_VALUE_LEAD {
                        value_result(node)
                    } else {
                        Step::NoValue
                    };
                }
                self.pos = Some(pos);
                return result;
            }
            length -= 1;
            pos = self.skip_value(pos);
            if length <= 1 || pos > self.u.len() {
                break;
            }
        }
        let u = self.at(pos);
        pos += 1;
        if unit == u {
            self.pos = Some(pos);
            let node = self.at(pos);
            if node >= K_MIN_VALUE_LEAD {
                value_result(node)
            } else {
                Step::NoValue
            }
        } else {
            self.pos = None;
            Step::NoMatch
        }
    }

    fn next_impl(&mut self, mut pos: usize, unit: u16) -> Step {
        let mut node = self.at(pos);
        pos += 1;
        loop {
            if node < K_MIN_LINEAR_MATCH {
                return self.branch_next(pos, node as i32, unit);
            } else if node < K_MIN_VALUE_LEAD {
                let length = (node - K_MIN_LINEAR_MATCH) as i32;
                let u = self.at(pos);
                pos += 1;
                if unit == u {
                    self.remaining = length - 1;
                    self.pos = Some(pos);
                    return if length - 1 < 0 && {
                        node = self.at(pos);
                        node >= K_MIN_VALUE_LEAD
                    } {
                        value_result(node)
                    } else {
                        Step::NoValue
                    };
                }
                break;
            } else if node & K_VALUE_IS_FINAL != 0 {
                break;
            } else {
                pos = Self::skip_node_value(pos, node);
                node &= K_NODE_TYPE_MASK;
            }
        }
        self.pos = None;
        Step::NoMatch
    }

    fn next(&mut self, unit: u16) -> Step {
        let Some(mut pos) = self.pos else {
            return Step::NoMatch;
        };
        let length = self.remaining;
        if length >= 0 {
            let u = self.at(pos);
            pos += 1;
            if unit == u {
                self.remaining = length - 1;
                self.pos = Some(pos);
                let node = self.at(pos);
                return if length - 1 < 0 && node >= K_MIN_VALUE_LEAD {
                    value_result(node)
                } else {
                    Step::NoValue
                };
            }
            self.pos = None;
            return Step::NoMatch;
        }
        self.next_impl(pos, unit)
    }

    fn first(&mut self, unit: u16) -> Step {
        self.remaining = -1;
        self.next_impl(0, unit)
    }

    fn first_for_code_point(&mut self, cp: i32) -> Step {
        if cp <= 0xffff {
            self.first(cp as u16)
        } else if self.first(lead(cp)).has_next() {
            self.next(trail(cp))
        } else {
            Step::NoMatch
        }
    }

    fn next_for_code_point(&mut self, cp: i32) -> Step {
        if cp <= 0xffff {
            self.next(cp as u16)
        } else if self.next(lead(cp)).has_next() {
            self.next(trail(cp))
        } else {
            Step::NoMatch
        }
    }
}

fn lead(cp: i32) -> u16 {
    (((cp - 0x10000) >> 10) + 0xd800) as u16
}
fn trail(cp: i32) -> u16 {
    (((cp - 0x10000) & 0x3ff) + 0xdc00) as u16
}
fn is_lead(u: u16) -> bool {
    (0xd800..0xdc00).contains(&u)
}
fn is_trail(u: u16) -> bool {
    (0xdc00..0xe000).contains(&u)
}

// ---- CollationData (collationdata.h, collationdatareader.cpp) ---------------------------------------------------

pub struct Data {
    trie: Trie,
    ce32s: U32s,
    ces: I64s,
    contexts: U16s,
    base: Option<&'static Data>,
    jamo_ce32s: Option<(U32s, usize)>,
    numeric_primary: u32,
    num_scripts: usize,
    scripts_index: U16s,
    script_starts: U16s,
    script_starts_length: usize,
}

impl Data {
    fn ce32(&self, c: i32) -> u32 {
        self.trie.get(c)
    }

    fn jamo(&self, i: usize) -> u32 {
        match self.jamo_ce32s {
            Some((s, start)) => s.get(start + i),
            None => self.base.map_or(0, |b| b.jamo(i)),
        }
    }

    fn ce_from_offset(&self, c: i32, ce32: u32) -> i64 {
        let data_ce = self.ces.get(index_of(ce32));
        let p = (data_ce >> 32) as u32;
        let lower32 = data_ce as i32;
        let offset = (c - (lower32 >> 8)) * (lower32 & 0x7f);
        make_ce(inc_three_byte_primary_by_offset(p, (lower32 & 0x80) != 0, offset))
    }

    fn script_index(&self, script: i32) -> usize {
        if script < 0 {
            0
        } else if (script as usize) < self.num_scripts {
            self.scripts_index.get(script as usize) as usize
        } else if script < REORDER_CODE_FIRST {
            0
        } else {
            let s = (script - REORDER_CODE_FIRST) as usize;
            if s < MAX_NUM_SPECIAL_REORDER_CODES {
                self.scripts_index.get(self.num_scripts + s) as usize
            } else {
                0
            }
        }
    }

    fn last_primary_for_group(&self, script: i32) -> u32 {
        let index = self.script_index(script);
        if index == 0 {
            return 0;
        }
        ((self.script_starts.get(index + 1) as u32) << 16).wrapping_sub(1)
    }

    fn add_low_script_range(&self, table: &mut [u8; 256], index: usize, mut low_start: i32) -> i32 {
        let start = self.script_starts.get(index) as i32;
        if (start & 0xff) < (low_start & 0xff) {
            low_start += 0x100;
        }
        table[index] = (low_start >> 8) as u8;
        let limit = self.script_starts.get(index + 1) as i32;
        ((low_start & 0xff00) + ((limit & 0xff00) - (start & 0xff00))) | (limit & 0xff)
    }

    fn add_high_script_range(&self, table: &mut [u8; 256], index: usize, mut high_limit: i32) -> i32 {
        let limit = self.script_starts.get(index + 1) as i32;
        if (limit & 0xff) > (high_limit & 0xff) {
            high_limit -= 0x100;
        }
        let start = self.script_starts.get(index) as i32;
        high_limit = ((high_limit & 0xff00) - ((limit & 0xff00) - (start & 0xff00))) | (start & 0xff);
        table[index] = (high_limit >> 8) as u8;
        high_limit
    }

    /// `makeReorderRanges`.
    fn reorder_ranges(&self, reorder: &[i32], latin_must_move: bool) -> Option<Vec<u32>> {
        let mut ranges = Vec::new();
        if reorder.is_empty() || (reorder.len() == 1 && reorder[0] == USCRIPT_UNKNOWN) {
            return Some(ranges);
        }
        let mut table = [0u8; 256];
        for code in [REORDER_RESERVED_BEFORE_LATIN, REORDER_RESERVED_AFTER_LATIN] {
            let index = self
                .scripts_index
                .get(self.num_scripts + (code - REORDER_CODE_FIRST) as usize) as usize;
            if index != 0 && index < 256 {
                table[index] = 0xff;
            }
        }
        let n = self.script_starts_length;
        if n < 2 {
            return None;
        }
        let mut low_start = self.script_starts.get(1) as i32;
        let mut high_limit = self.script_starts.get(n - 1) as i32;
        let mut specials: u32 = 0;
        for &r in reorder {
            let code = r - REORDER_CODE_FIRST;
            if (0..MAX_NUM_SPECIAL_REORDER_CODES as i32).contains(&code) {
                specials |= 1 << code;
            }
        }
        for i in 0..MAX_NUM_SPECIAL_REORDER_CODES {
            let index = self.scripts_index.get(self.num_scripts + i) as usize;
            if index != 0 && index < 256 && (specials & (1 << i)) == 0 {
                low_start = self.add_low_script_range(&mut table, index, low_start);
            }
        }
        let mut skipped_reserved = 0;
        if specials == 0 && reorder[0] == USCRIPT_LATIN && !latin_must_move {
            let index = self.scripts_index.get(USCRIPT_LATIN as usize) as usize;
            let start = self.script_starts.get(index) as i32;
            skipped_reserved = start - low_start;
            low_start = start;
        }
        let mut length = reorder.len();
        let mut has_reorder_to_end = false;
        let mut i = 0;
        while i < length {
            let script = reorder[i];
            i += 1;
            if script == USCRIPT_UNKNOWN {
                has_reorder_to_end = true;
                while i < length {
                    length -= 1;
                    let script = reorder[length];
                    if script == USCRIPT_UNKNOWN || script == REORDER_CODE_DEFAULT {
                        return None;
                    }
                    let index = self.script_index(script);
                    if index == 0 || index >= 256 {
                        continue;
                    }
                    if table[index] != 0 {
                        return None;
                    }
                    high_limit = self.add_high_script_range(&mut table, index, high_limit);
                }
                break;
            }
            if script == REORDER_CODE_DEFAULT {
                return None;
            }
            let index = self.script_index(script);
            if index == 0 || index >= 256 {
                continue;
            }
            if table[index] != 0 {
                return None;
            }
            low_start = self.add_low_script_range(&mut table, index, low_start);
        }
        for i in 1..n - 1 {
            if i >= 256 || table[i] != 0 {
                continue;
            }
            let start = self.script_starts.get(i) as i32;
            if !has_reorder_to_end && start > low_start {
                low_start = start;
            }
            low_start = self.add_low_script_range(&mut table, i, low_start);
        }
        if low_start > high_limit {
            if (low_start - (skipped_reserved & 0xff00)) <= high_limit && !latin_must_move {
                return self.reorder_ranges(reorder, true);
            }
            return None;
        }
        let mut offset: i32 = 0;
        let mut i = 1;
        loop {
            let mut next_offset = offset;
            while i < n - 1 {
                let new_lead = if i < 256 { table[i] } else { 0 };
                if new_lead != 0xff {
                    next_offset = new_lead as i32 - (self.script_starts.get(i) as i32 >> 8);
                    if next_offset != offset {
                        break;
                    }
                }
                i += 1;
            }
            if offset != 0 || i < n - 1 {
                ranges.push(((self.script_starts.get(i) as u32) << 16) | (offset as u32 & 0xffff));
            }
            if i == n - 1 {
                break;
            }
            offset = next_offset;
            i += 1;
        }
        Some(ranges)
    }
}

/// The script reordering of a collator: a lead-byte table and, for split bytes, ranges.
#[derive(Clone)]
pub struct Reorder {
    table: [u8; 256],
    min_high_no_reorder: u32,
    ranges: Vec<u32>,
}

impl Reorder {
    fn reorder(&self, p: u32) -> u32 {
        let b = self.table[(p >> 24) as usize];
        if b != 0 || p <= NO_CE_PRIMARY {
            ((b as u32) << 24) | (p & 0xffffff)
        } else {
            if p >= self.min_high_no_reorder {
                return p;
            }
            let q = p | 0xffff;
            for &r in &self.ranges {
                if q < r {
                    return p.wrapping_add(r << 24);
                }
            }
            p
        }
    }

    /// `setReordering`: the table built from ranges.
    fn from_ranges(ranges: &[u32]) -> Option<Reorder> {
        if ranges.len() < 2 {
            return None;
        }
        let min_high_no_reorder = ranges[ranges.len() - 1] & 0xffff0000;
        let mut table = [0u8; 256];
        let mut b = 0usize;
        let mut first_split = None;
        for (i, &pair) in ranges.iter().enumerate() {
            let limit1 = (pair >> 24) as usize;
            while b < limit1 {
                table[b] = (b as u32).wrapping_add(pair) as u8;
                b += 1;
            }
            if (pair & 0xff0000) != 0 {
                table[limit1] = 0;
                b = limit1 + 1;
                if first_split.is_none() {
                    first_split = Some(i);
                }
            }
        }
        while b <= 0xff {
            table[b] = b as u8;
            b += 1;
        }
        Some(Reorder {
            table,
            min_high_no_reorder,
            ranges: first_split.map_or_else(Vec::new, |i| ranges[i..].to_vec()),
        })
    }
}

/// The settings of a collator: options and variable top as `CollationSettings` keeps them, and the reordering.
#[derive(Clone, Copy)]
pub struct Settings {
    pub options: i32,
    variable_top: u32,
    reorder: Option<&'static Reorder>,
}

impl Settings {
    pub fn strength(&self) -> i32 {
        self.options >> STRENGTH_SHIFT
    }
    pub fn set_strength(&mut self, s: i32) {
        self.options = (self.options & !STRENGTH_MASK) | (s << STRENGTH_SHIFT);
    }
    pub fn set_flag(&mut self, bit: i32, on: bool) {
        if on {
            self.options |= bit;
        } else {
            self.options &= !bit;
        }
    }
    /// `UCOL_OFF`, `UCOL_LOWER_FIRST` or `UCOL_UPPER_FIRST` as 0, 1, 2.
    pub fn set_case_first(&mut self, v: u8) {
        let no = self.options & !CASE_FIRST_AND_UPPER_MASK;
        self.options = match v {
            1 => no | CASE_FIRST,
            2 => no | CASE_FIRST_AND_UPPER_MASK,
            _ => no,
        };
    }
    pub fn case_first(&self) -> u8 {
        match self.options & CASE_FIRST_AND_UPPER_MASK {
            0 => 0,
            CASE_FIRST => 1,
            _ => 2,
        }
    }
    pub fn set_shifted(&mut self, on: bool) {
        self.options = (self.options & !ALTERNATE_MASK) | if on { SHIFTED } else { 0 };
    }
}

/// A collator's data and settings as loaded from a tailoring.
pub struct Tailoring {
    pub data: &'static Data,
    pub settings: Settings,
}

fn read_index(ix: &U32s, n: usize, i: usize) -> usize {
    if i < n {
        ix.get(i) as usize
    } else {
        0
    }
}

/// `CollationDataReader::read`: the data and settings of a tailoring, or of the root when `base` is `None`.
fn read_tailoring(base: Option<&'static Tailoring>, bytes: &'static [u8]) -> Option<Tailoring> {
    let mut b = bytes;
    if base.is_some() {
        if b.len() < 24 || b[2] != 0xda || b[3] != 0x27 {
            return None;
        }
        let header = u16::from_le_bytes([b[0], b[1]]) as usize;
        b = b.get(header..)?;
    }
    let ix = U32s(b);
    let n = ix.get(0) as usize;
    if n < 2 || ix.len() < n {
        return None;
    }
    let part = |i: usize| -> &'static [u8] {
        let start = read_index(&ix, n, i);
        let end = read_index(&ix, n, i + 1);
        if end > start {
            b.get(start..end).unwrap_or(&[])
        } else {
            &[]
        }
    };
    let options_ix = ix.get(1);
    let base_data = base.map(|t| t.data);
    // Reorder codes, with the ranges as their trailing entries.
    let codes_part = U32s(part(5));
    let mut codes: Vec<i32> = (0..codes_part.len()).map(|i| codes_part.get(i) as i32).collect();
    let mut ranges: Vec<u32> = Vec::new();
    while !codes.is_empty() && (*codes.last()? as u32 & 0xffff0000) != 0 && ranges.len() < codes.len() {
        ranges.insert(0, codes.pop()? as u32);
    }
    let table_part = part(6);
    let trie_part = part(7);
    let data: &'static Data = if trie_part.len() >= 8 {
        let jamo_start = ix.get(4) as i32;
        let ce32s = U32s(part(11));
        let scripts = U16s(part(16));
        let (num_scripts, scripts_index, script_starts, script_starts_length) = if scripts.len() >= 2 {
            let ns = scripts.get(0) as usize;
            let len = scripts.len().checked_sub(1 + ns + 16)?;
            (ns, scripts.from(1), scripts.from(1 + ns + 16), len)
        } else {
            let bd = base_data?;
            (
                bd.num_scripts,
                bd.scripts_index,
                bd.script_starts,
                bd.script_starts_length,
            )
        };
        Box::leak(Box::new(Data {
            trie: Trie::read(trie_part)?,
            ce32s,
            ces: I64s(part(9)),
            contexts: U16s(part(13)),
            base: base_data,
            jamo_ce32s: (jamo_start >= 0).then_some((ce32s, jamo_start as usize)),
            numeric_primary: options_ix & 0xff00_0000,
            num_scripts,
            scripts_index,
            script_starts,
            script_starts_length,
        }))
    } else {
        base_data?
    };
    let mut settings = match base {
        Some(t) => t.settings,
        None => Settings {
            options: (TERTIARY << STRENGTH_SHIFT) | (1 << MAX_VARIABLE_SHIFT),
            variable_top: 0,
            reorder: None,
        },
    };
    let options = (options_ix & 0xffff) as i32;
    if !(options == settings.options && settings.variable_top != 0 && codes.is_empty() && settings.reorder.is_none()) {
        settings.options = options;
        let max_variable = (options & MAX_VARIABLE_MASK) >> MAX_VARIABLE_SHIFT;
        settings.variable_top = data.last_primary_for_group(REORDER_CODE_FIRST + max_variable);
        if settings.variable_top == 0 {
            return None;
        }
        if !codes.is_empty() {
            let bd = base_data?;
            let table_ok = table_part.len() >= 256 && {
                let table: &[u8] = &table_part[..256];
                if ranges.is_empty() {
                    !table[1..].contains(&0)
                } else {
                    ranges.len() >= 2 && (ranges[0] & 0xffff) == 0 && (ranges[ranges.len() - 1] & 0xffff) != 0
                }
            };
            let reorder = if table_ok {
                let mut table = [0u8; 256];
                table.copy_from_slice(&table_part[..256]);
                let first_split = ranges.iter().position(|r| (r & 0xff0000) != 0);
                Some(match first_split {
                    None => Reorder {
                        table,
                        min_high_no_reorder: 0,
                        ranges: Vec::new(),
                    },
                    Some(i) => Reorder {
                        table,
                        min_high_no_reorder: ranges[ranges.len() - 1] & 0xffff0000,
                        ranges: ranges[i..].to_vec(),
                    },
                })
            } else {
                let r = bd.reorder_ranges(&codes, false)?;
                if r.is_empty() {
                    None
                } else {
                    Reorder::from_ranges(&r)
                }
            };
            settings.reorder = reorder.map(|r| &*Box::leak(Box::new(r)));
        }
    }
    Some(Tailoring { data, settings })
}

// ---- loading (ucol_res.cpp) -------------------------------------------------------------------------------------

/// The root collator.
pub fn root() -> Result<&'static Tailoring, String> {
    static ROOT: OnceLock<Result<&'static Tailoring, String>> = OnceLock::new();
    ROOT.get_or_init(|| {
        let bytes = super::icu_data::get("coll/ucadata.icu")?.ok_or("the ICU data has no root collation")?;
        let header = u16::from_le_bytes([bytes[0], bytes[1]]) as usize;
        let t =
            read_tailoring(None, bytes.get(header..).unwrap_or(&[])).ok_or("the root collation could not be read")?;
        Ok(&*Box::leak(Box::new(t)))
    })
    .clone()
}

fn bundle(name: &str) -> Result<Option<Bundle>, String> {
    Ok(super::icu_data::get(&format!("coll/{name}.res"))?.and_then(Bundle::open))
}

/// A tailoring by the bundle it is in and its type.
fn load_tailoring(locale: &str, kind: &str) -> Result<Option<&'static Tailoring>, String> {
    static CACHE: OnceLock<Mutex<HashMap<String, Option<&'static Tailoring>>>> = OnceLock::new();
    let key = format!("{locale}@{kind}");
    let cache = CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    if let Some(t) = cache.lock().map_err(|e| e.to_string())?.get(&key) {
        return Ok(*t);
    }
    let root = root()?;
    let t = match bundle(locale)?
        .and_then(|b| b.root().get("collations"))
        .and_then(|c| c.get(kind))
        .and_then(|d| d.get("%%CollationBin"))
        .and_then(|b| b.binary())
    {
        Some(bin) => read_tailoring(Some(root), bin).map(|t| &*Box::leak(Box::new(t))),
        None => None,
    };
    cache.lock().map_err(|e| e.to_string())?.insert(key, t);
    Ok(t)
}

/// The parent of a bundle in the collation tree, `None` above the root.
fn parent(name: &str) -> Result<Option<String>, String> {
    if name == "root" {
        return Ok(None);
    }
    if let Some(p) = bundle(name)?
        .and_then(|b| b.root().get("%%Parent"))
        .and_then(|p| p.string())
    {
        return Ok(Some(p));
    }
    Ok(Some(match name.rfind('_') {
        Some(i) => name[..i].to_string(),
        None => "root".to_string(),
    }))
}

/// The bundle a locale opens to: itself or the nearest ancestor that exists, aliases followed.
fn open_bundle(name: &str) -> Result<String, String> {
    let mut name = name.to_string();
    for _ in 0..16 {
        match bundle(&name)? {
            Some(b) => match b.root().get("%%ALIAS").and_then(|a| a.string()) {
                Some(target) => name = target,
                None => return Ok(name),
            },
            None => match parent(&name)? {
                Some(p) => name = p,
                None => return Ok("root".into()),
            },
        }
    }
    Ok("root".into())
}

/// A value under `collations` looked up through a bundle's ancestors: the bundle it was found in, and the value.
fn collations_lookup(start: &str, kind: &str) -> Result<Option<(String, Option<String>)>, String> {
    let mut name = start.to_string();
    for _ in 0..16 {
        if let Some(c) = bundle(&name)?.and_then(|b| b.root().get("collations")) {
            if let Some(v) = c.get(kind) {
                return Ok(Some((name, v.string())));
            }
        }
        match parent(&name)? {
            Some(p) => name = open_bundle(&p)?,
            None => return Ok(None),
        }
    }
    Ok(None)
}

/// What a request resolved to: the bundle the locale opened to (ICU's valid locale), the type found and the
/// locale's default type, and the bundle the type was found in, which [`tailoring`] loads it from.
pub struct Loaded {
    pub valid: String,
    pub kind: String,
    pub default_kind: String,
    pub bundle: String,
}

/// The tailoring of a type in a bundle, as [`load`] found it; `None` when there is no such tailoring.
pub fn tailoring(bundle: &str, kind: &str) -> Result<Option<&'static Tailoring>, String> {
    if bundle == "root" && kind == "standard" {
        return root().map(Some);
    }
    load_tailoring(bundle, kind)
}

/// `CollationLoader`: where the tailoring of an ICU locale id (`de_AT`) and an optional collation type is.
pub fn load(locale: &str, kind: Option<&str>) -> Result<Loaded, String> {
    let valid = open_bundle(locale)?;
    let default_kind = collations_lookup(&valid, "default")?
        .and_then(|(_, v)| v)
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| "standard".to_string());
    let mut kind = kind.map(str::to_string).unwrap_or_else(|| default_kind.clone());
    let mut tried_default = kind == default_kind;
    let mut tried_search = kind == "search";
    let mut tried_standard = kind == "standard";
    loop {
        if let Some((actual, _)) = collations_lookup(&valid, &kind)? {
            if tailoring(&actual, &kind)?.is_some() {
                return Ok(Loaded {
                    valid,
                    kind,
                    default_kind,
                    bundle: actual,
                });
            }
        }
        if !tried_search && kind.len() > 6 && kind.starts_with("search") {
            tried_search = true;
            kind.truncate(6);
        } else if !tried_default {
            tried_default = true;
            kind = default_kind.clone();
        } else if !tried_standard {
            tried_standard = true;
            kind = "standard".into();
        } else {
            return Ok(Loaded {
                valid,
                kind: "standard".into(),
                default_kind,
                bundle: "root".into(),
            });
        }
    }
}

/// The collation types of a locale and its parents, as `Collator::getKeywordValuesForLocale` lists them.
pub fn types_in_chain(locale: &str) -> Result<Vec<String>, String> {
    let mut out: Vec<String> = Vec::new();
    let mut name = open_bundle(locale)?;
    for _ in 0..16 {
        if let Some(c) = bundle(&name)?.and_then(|b| b.root().get("collations")) {
            for k in c.keys() {
                if k != "default" && !k.starts_with("private-") && !out.contains(&k) {
                    out.push(k);
                }
            }
        }
        match parent(&name)? {
            Some(p) => name = open_bundle(&p)?,
            None => break,
        }
    }
    Ok(out)
}

// ---- iteration (collationiterator.cpp, utf16collationiterator.cpp) ----------------------------------------------

struct Skipped {
    old: Vec<u16>,
    new: Vec<u16>,
    pos: usize,
    skip_length_at_match: usize,
    state: Option<TrieState>,
}

fn char32_at(s: &[u16], i: usize) -> i32 {
    let u = s.get(i).copied().unwrap_or(0);
    if is_lead(u) {
        if let Some(&t) = s.get(i + 1) {
            if is_trail(t) {
                return (((u as i32) - 0xd800) << 10) + ((t as i32) - 0xdc00) + 0x10000;
            }
        }
    } else if is_trail(u) && i > 0 {
        let l = s[i - 1];
        if is_lead(l) {
            return (((l as i32) - 0xd800) << 10) + ((u as i32) - 0xdc00) + 0x10000;
        }
    }
    u as i32
}

/// `UnicodeString::moveIndex32`.
fn move_index32(s: &[u16], mut i: usize, delta: i32) -> usize {
    if delta > 0 {
        for _ in 0..delta {
            if i >= s.len() {
                break;
            }
            i += 1;
            if is_lead(s[i - 1]) && i < s.len() && is_trail(s[i]) {
                i += 1;
            }
        }
    } else {
        for _ in 0..(-delta) {
            if i == 0 {
                break;
            }
            i -= 1;
            if is_trail(s[i]) && i > 0 && is_lead(s[i - 1]) {
                i -= 1;
            }
        }
    }
    i
}

fn push_cp(s: &mut Vec<u16>, c: i32) {
    if c > 0xffff {
        s.push(lead(c));
        s.push(trail(c));
    } else {
        s.push(c as u16);
    }
}

impl Skipped {
    fn is_empty(&self) -> bool {
        self.old.is_empty()
    }
    fn has_next(&self) -> bool {
        self.pos < self.old.len()
    }
    fn next(&mut self) -> i32 {
        let c = char32_at(&self.old, self.pos);
        self.pos += if c > 0xffff { 2 } else { 1 };
        c
    }
    fn inc_beyond(&mut self) {
        self.pos += 1;
    }
    fn backward_num_code_points(&mut self, n: i32) -> i32 {
        let length = self.old.len() as i32;
        let beyond = self.pos as i32 - length;
        if beyond > 0 {
            if beyond >= n {
                self.pos -= n as usize;
                n
            } else {
                self.pos = move_index32(&self.old, length as usize, beyond - n);
                beyond
            }
        } else {
            self.pos = move_index32(&self.old, self.pos, -n);
            0
        }
    }
    fn set_first_skipped(&mut self, c: i32) {
        self.skip_length_at_match = 0;
        self.new.clear();
        push_cp(&mut self.new, c);
    }
    fn skip(&mut self, c: i32) {
        push_cp(&mut self.new, c);
    }
    fn record_match(&mut self) {
        self.skip_length_at_match = self.new.len();
    }
    fn replace_match(&mut self) {
        let keep = self.old.split_off(self.pos.min(self.old.len()));
        self.old = self.new[..self.skip_length_at_match].to_vec();
        self.old.extend(keep);
        self.pos = 0;
    }
    fn clear(&mut self) {
        self.old.clear();
        self.pos = 0;
    }
}

struct Iter<'t> {
    data: &'static Data,
    text: &'t [u16],
    pos: usize,
    ces: Vec<i64>,
    ces_index: usize,
    skipped: Option<Skipped>,
    num_cp_fwd: i32,
    numeric: bool,
}

/// The FCD value of a code point of NFD text: its combining class as both lead and trail.
fn fcd16(c: i32) -> u16 {
    if c < 0x300 {
        return 0;
    }
    let cc = super::intl_norm::ccc(c as u32) as u16;
    (cc << 8) | cc
}

impl<'t> Iter<'t> {
    fn new(data: &'static Data, text: &'t [u16], numeric: bool) -> Iter<'t> {
        Iter {
            data,
            text,
            pos: 0,
            ces: Vec::with_capacity(40),
            ces_index: 0,
            skipped: None,
            num_cp_fwd: -1,
            numeric,
        }
    }

    fn next_code_point(&mut self) -> i32 {
        if self.pos >= self.text.len() {
            return -1;
        }
        let c = self.text[self.pos];
        self.pos += 1;
        if is_lead(c) && self.pos < self.text.len() && is_trail(self.text[self.pos]) {
            let t = self.text[self.pos];
            self.pos += 1;
            return (((c as i32) - 0xd800) << 10) + ((t as i32) - 0xdc00) + 0x10000;
        }
        c as i32
    }

    fn previous_code_point(&mut self) -> i32 {
        if self.pos == 0 {
            return -1;
        }
        self.pos -= 1;
        let c = self.text[self.pos];
        if is_trail(c) && self.pos > 0 && is_lead(self.text[self.pos - 1]) {
            self.pos -= 1;
            let l = self.text[self.pos];
            return (((l as i32) - 0xd800) << 10) + ((c as i32) - 0xdc00) + 0x10000;
        }
        c as i32
    }

    fn forward_num_code_points(&mut self, mut n: i32) {
        while n > 0 && self.pos < self.text.len() {
            let c = self.text[self.pos];
            self.pos += 1;
            n -= 1;
            if is_lead(c) && self.pos < self.text.len() && is_trail(self.text[self.pos]) {
                self.pos += 1;
            }
        }
    }

    fn backward_num_code_points(&mut self, mut n: i32) {
        while n > 0 && self.pos > 0 {
            self.pos -= 1;
            let c = self.text[self.pos];
            n -= 1;
            if is_trail(c) && self.pos > 0 && is_lead(self.text[self.pos - 1]) {
                self.pos -= 1;
            }
        }
    }

    fn handle_next_ce32(&mut self) -> (i32, u32) {
        if self.pos >= self.text.len() {
            return (-1, FALLBACK_CE32);
        }
        let c = self.text[self.pos];
        self.pos += 1;
        (c as i32, self.data.trie.get_unit(c as u32))
    }

    fn handle_get_trail_surrogate(&mut self) -> u16 {
        if self.pos >= self.text.len() {
            return 0;
        }
        let t = self.text[self.pos];
        if is_trail(t) {
            self.pos += 1;
        }
        t
    }

    fn next_ce(&mut self) -> i64 {
        if self.ces_index < self.ces.len() {
            let ce = self.ces[self.ces_index];
            self.ces_index += 1;
            return ce;
        }
        let (c, mut ce32) = self.handle_next_ce32();
        let mut t = ce32 & 0xff;
        if t < SPECIAL_CE32_LOW_BYTE {
            let ce = ce_from_simple(ce32);
            self.ces.push(ce);
            self.ces_index += 1;
            return ce;
        }
        let d: &'static Data;
        if t == SPECIAL_CE32_LOW_BYTE {
            if c < 0 {
                self.ces.push(NO_CE);
                self.ces_index += 1;
                return NO_CE;
            }
            d = match self.data.base {
                Some(b) => b,
                None => self.data,
            };
            ce32 = d.ce32(c);
            t = ce32 & 0xff;
            if t < SPECIAL_CE32_LOW_BYTE {
                let ce = ce_from_simple(ce32);
                self.ces.push(ce);
                self.ces_index += 1;
                return ce;
            }
        } else {
            d = self.data;
        }
        if t == LONG_PRIMARY_CE32_LOW_BYTE {
            let ce = (((ce32 - t) as i64) << 32) | COMMON_SEC_AND_TER_CE;
            self.ces.push(ce);
            self.ces_index += 1;
            return ce;
        }
        self.append_ces_from_ce32(d, c, ce32, true);
        match self.ces.get(self.ces_index) {
            Some(&ce) => {
                self.ces_index += 1;
                ce
            }
            None => {
                // Nothing was appended: the end.
                self.ces.push(NO_CE);
                self.ces_index += 1;
                NO_CE
            }
        }
    }

    fn set_current_ce(&mut self, ce: i64) {
        if let Some(slot) = self.ces.get_mut(self.ces_index.wrapping_sub(1)) {
            *slot = ce;
        }
    }

    fn get_ce(&self, i: usize) -> i64 {
        self.ces.get(i).copied().unwrap_or(NO_CE)
    }

    fn append_ces_from_ce32(&mut self, mut d: &'static Data, mut c: i32, mut ce32: u32, forward: bool) {
        // Each pass resolves one level of indirection; data loops are cut off.
        for _ in 0..64 {
            if !is_special(ce32) {
                break;
            }
            match tag(ce32) {
                LONG_PRIMARY_TAG => {
                    self.ces
                        .push((((ce32 & 0xffffff00) as i64) << 32) | COMMON_SEC_AND_TER_CE);
                    return;
                }
                LONG_SECONDARY_TAG => {
                    self.ces.push((ce32 & 0xffffff00) as i64);
                    return;
                }
                LATIN_EXPANSION_TAG => {
                    self.ces.push(
                        (((ce32 & 0xff000000) as i64) << 32) | COMMON_SECONDARY_CE | (((ce32 & 0xff0000) >> 8) as i64),
                    );
                    self.ces.push((((ce32 & 0xff00) as i64) << 16) | COMMON_TERTIARY_CE);
                    return;
                }
                EXPANSION32_TAG => {
                    let i = index_of(ce32);
                    for k in 0..length_of(ce32).max(1) {
                        self.ces.push(ce_from_ce32(d.ce32s.get(i + k)));
                    }
                    return;
                }
                EXPANSION_TAG => {
                    let i = index_of(ce32);
                    for k in 0..length_of(ce32).max(1) {
                        self.ces.push(d.ces.get(i + k));
                    }
                    return;
                }
                PREFIX_TAG => {
                    if forward {
                        self.backward_num_code_points(1);
                    }
                    ce32 = self.ce32_from_prefix(d, ce32);
                    if forward {
                        self.forward_num_code_points(1);
                    }
                }
                CONTRACTION_TAG => {
                    let p = d.contexts.from(index_of(ce32));
                    let default_ce32 = ((p.get(0) as u32) << 16) | p.get(1) as u32;
                    if !forward {
                        ce32 = default_ce32;
                        continue;
                    }
                    let next_cp;
                    if self.skipped.is_none() && self.num_cp_fwd < 0 {
                        next_cp = self.next_code_point();
                        if next_cp < 0 {
                            ce32 = default_ce32;
                            continue;
                        } else if (ce32 & CONTRACT_NEXT_CCC) != 0 && fcd16(next_cp) <= 0xff {
                            self.backward_num_code_points(1);
                            ce32 = default_ce32;
                            continue;
                        }
                    } else {
                        next_cp = self.next_skipped_code_point();
                        if next_cp < 0 {
                            ce32 = default_ce32;
                            continue;
                        } else if (ce32 & CONTRACT_NEXT_CCC) != 0 && fcd16(next_cp) <= 0xff {
                            self.backward_num_skipped(1);
                            ce32 = default_ce32;
                            continue;
                        }
                    }
                    ce32 = self.next_ce32_from_contraction(d, ce32, p.from(2), default_ce32, next_cp);
                    if ce32 == NO_CE32 {
                        return;
                    }
                }
                DIGIT_TAG => {
                    if self.numeric {
                        self.append_numeric_ces(ce32, forward);
                        return;
                    }
                    ce32 = d.ce32s.get(index_of(ce32));
                }
                U0000_TAG => {
                    ce32 = d.ce32s.get(0);
                }
                HANGUL_TAG => {
                    c -= 0xac00;
                    let t = c % 28;
                    c /= 28;
                    let v = c % 21;
                    c /= 21;
                    if (ce32 & HANGUL_NO_SPECIAL_JAMO) != 0 {
                        self.ces.push(ce_from_ce32(d.jamo(c as usize)));
                        self.ces.push(ce_from_ce32(d.jamo(19 + v as usize)));
                        if t != 0 {
                            self.ces.push(ce_from_ce32(d.jamo(39 + t as usize)));
                        }
                        return;
                    }
                    self.append_ces_from_ce32(d, -1, d.jamo(c as usize), forward);
                    self.append_ces_from_ce32(d, -1, d.jamo(19 + v as usize), forward);
                    if t == 0 {
                        return;
                    }
                    ce32 = d.jamo(39 + t as usize);
                    c = -1;
                }
                LEAD_SURROGATE_TAG => {
                    let trail_unit = self.handle_get_trail_surrogate();
                    if is_trail(trail_unit) {
                        c = (((c - 0xd800) << 10) + (trail_unit as i32 - 0xdc00)) + 0x10000;
                        let kind = ce32 & LEAD_TYPE_MASK;
                        if kind == LEAD_ALL_UNASSIGNED {
                            ce32 = UNASSIGNED_CE32;
                        } else {
                            let own = if kind == LEAD_ALL_FALLBACK {
                                FALLBACK_CE32
                            } else {
                                d.trie.get_supplementary(c)
                            };
                            if own == FALLBACK_CE32 {
                                if let Some(b) = d.base {
                                    d = b;
                                }
                                ce32 = d.trie.get_supplementary(c);
                            } else {
                                ce32 = own;
                            }
                        }
                    } else {
                        ce32 = UNASSIGNED_CE32;
                    }
                }
                OFFSET_TAG => {
                    self.ces.push(d.ce_from_offset(c, ce32));
                    return;
                }
                IMPLICIT_TAG => {
                    if c < 0 {
                        return;
                    }
                    if (0xd800..0xe000).contains(&c) {
                        ce32 = FFFD_CE32;
                        continue;
                    }
                    self.ces.push(make_ce(unassigned_primary(c)));
                    return;
                }
                _ => {
                    // FALLBACK_TAG or a reserved tag: not valid data here.
                    return;
                }
            }
        }
        self.ces.push(ce_from_simple(ce32));
    }

    fn ce32_from_prefix(&mut self, d: &'static Data, ce32: u32) -> u32 {
        let p = d.contexts.from(index_of(ce32));
        let mut ce32 = ((p.get(0) as u32) << 16) | p.get(1) as u32;
        let mut prefixes = UTrie::new(p.from(2));
        let mut look_behind = 0;
        loop {
            let c = self.previous_code_point();
            if c < 0 {
                break;
            }
            look_behind += 1;
            let m = prefixes.next_for_code_point(c);
            if m.has_value() {
                ce32 = prefixes.value() as u32;
            }
            if !m.has_next() {
                break;
            }
        }
        self.forward_num_code_points(look_behind);
        ce32
    }

    fn next_skipped_code_point(&mut self) -> i32 {
        if let Some(s) = &mut self.skipped {
            if s.has_next() {
                return s.next();
            }
        }
        if self.num_cp_fwd == 0 {
            return -1;
        }
        let c = self.next_code_point();
        if let Some(s) = &mut self.skipped {
            if !s.is_empty() && c >= 0 {
                s.inc_beyond();
            }
        }
        if self.num_cp_fwd > 0 && c >= 0 {
            self.num_cp_fwd -= 1;
        }
        c
    }

    fn backward_num_skipped(&mut self, mut n: i32) {
        if let Some(s) = &mut self.skipped {
            if !s.is_empty() {
                n = s.backward_num_code_points(n);
            }
        }
        self.backward_num_code_points(n);
        if self.num_cp_fwd >= 0 {
            self.num_cp_fwd += n;
        }
    }

    fn skipped_nonempty(&self) -> bool {
        self.skipped.as_ref().is_some_and(|s| !s.is_empty())
    }

    fn next_ce32_from_contraction(
        &mut self,
        d: &'static Data,
        contraction_ce32: u32,
        p: U16s,
        mut ce32: u32,
        mut c: i32,
    ) -> u32 {
        let mut look_ahead = 1;
        let mut since_match = 1;
        let mut suffixes = UTrie::new(p);
        if self.skipped_nonempty() {
            let st = suffixes.save();
            if let Some(s) = &mut self.skipped {
                s.state = Some(st);
            }
        }
        let mut m = suffixes.first_for_code_point(c);
        loop {
            if m.has_value() {
                ce32 = suffixes.value() as u32;
                if !m.has_next() {
                    return ce32;
                }
                c = self.next_skipped_code_point();
                if c < 0 {
                    return ce32;
                }
                if self.skipped_nonempty() {
                    let st = suffixes.save();
                    if let Some(s) = &mut self.skipped {
                        s.state = Some(st);
                    }
                }
                since_match = 1;
            } else {
                let next_cp = if m == Step::NoMatch {
                    -1
                } else {
                    self.next_skipped_code_point()
                };
                if m == Step::NoMatch || next_cp < 0 {
                    if (contraction_ce32 & CONTRACT_TRAILING_CCC) != 0
                        && ((contraction_ce32 & CONTRACT_SINGLE_CP_NO_MATCH) == 0 || since_match < look_ahead)
                    {
                        if since_match > 1 {
                            self.backward_num_skipped(since_match);
                            c = self.next_skipped_code_point();
                            look_ahead -= since_match - 1;
                            since_match = 1;
                        }
                        if fcd16(c) > 0xff {
                            return self.next_ce32_from_discontiguous_contraction(d, suffixes, ce32, look_ahead, c);
                        }
                    }
                    break;
                }
                c = next_cp;
                since_match += 1;
            }
            look_ahead += 1;
            m = suffixes.next_for_code_point(c);
        }
        self.backward_num_skipped(since_match);
        ce32
    }

    fn next_ce32_from_discontiguous_contraction(
        &mut self,
        mut d: &'static Data,
        mut suffixes: UTrie,
        mut ce32: u32,
        mut look_ahead: i32,
        mut c: i32,
    ) -> u32 {
        let mut fcd = fcd16(c);
        let next_cp = self.next_skipped_code_point();
        if next_cp < 0 {
            self.backward_num_skipped(1);
            return ce32;
        }
        look_ahead += 1;
        let mut prev_cc = (fcd & 0xff) as u8;
        fcd = fcd16(next_cp);
        if fcd <= 0xff {
            self.backward_num_skipped(2);
            return ce32;
        }
        if !self.skipped_nonempty() {
            if self.skipped.is_none() {
                self.skipped = Some(Skipped {
                    old: Vec::new(),
                    new: Vec::new(),
                    pos: 0,
                    skip_length_at_match: 0,
                    state: None,
                });
            }
            suffixes.reset();
            if look_ahead > 2 {
                self.backward_num_code_points(look_ahead);
                let cp = self.next_code_point();
                suffixes.first_for_code_point(cp);
                for _ in 3..look_ahead {
                    let cp = self.next_code_point();
                    suffixes.next_for_code_point(cp);
                }
                self.forward_num_code_points(2);
            }
            let st = suffixes.save();
            if let Some(s) = &mut self.skipped {
                s.state = Some(st);
            }
        } else if let Some(st) = self.skipped.as_ref().and_then(|s| s.state) {
            suffixes.restore(st);
        }
        if let Some(s) = &mut self.skipped {
            s.set_first_skipped(c);
        }
        let mut since_match = 2;
        c = next_cp;
        loop {
            let mut matched = false;
            if prev_cc < (fcd >> 8) as u8 {
                let m = suffixes.next_for_code_point(c);
                if m.has_value() {
                    matched = true;
                    ce32 = suffixes.value() as u32;
                    since_match = 0;
                    if let Some(s) = &mut self.skipped {
                        s.record_match();
                    }
                    if !m.has_next() {
                        break;
                    }
                    let st = suffixes.save();
                    if let Some(s) = &mut self.skipped {
                        s.state = Some(st);
                    }
                }
            }
            if !matched {
                if let Some(s) = &mut self.skipped {
                    s.skip(c);
                    if let Some(st) = s.state {
                        suffixes.restore(st);
                    }
                }
                prev_cc = (fcd & 0xff) as u8;
            }
            c = self.next_skipped_code_point();
            if c < 0 {
                break;
            }
            since_match += 1;
            fcd = fcd16(c);
            if fcd <= 0xff {
                break;
            }
        }
        self.backward_num_skipped(since_match);
        let is_top = self.skipped.as_ref().is_none_or(|s| s.is_empty());
        if let Some(s) = &mut self.skipped {
            s.replace_match();
        }
        if is_top && self.skipped_nonempty() {
            c = -1;
            for _ in 0..1024 {
                self.append_ces_from_ce32(d, c, ce32, true);
                let Some(s) = &mut self.skipped else { break };
                if !s.has_next() {
                    break;
                }
                c = s.next();
                ce32 = self.data.ce32(c);
                if ce32 == FALLBACK_CE32 {
                    d = self.data.base.unwrap_or(self.data);
                    ce32 = d.ce32(c);
                } else {
                    d = self.data;
                }
            }
            if let Some(s) = &mut self.skipped {
                s.clear();
            }
            ce32 = NO_CE32;
        }
        ce32
    }

    fn append_numeric_ces(&mut self, mut ce32: u32, forward: bool) {
        let mut digits: Vec<u8> = Vec::new();
        if forward {
            loop {
                digits.push(((ce32 >> 8) & 0xf) as u8);
                if self.num_cp_fwd == 0 {
                    break;
                }
                let c = self.next_code_point();
                if c < 0 {
                    break;
                }
                ce32 = self.data.ce32(c);
                if ce32 == FALLBACK_CE32 {
                    ce32 = self.data.base.unwrap_or(self.data).ce32(c);
                }
                if !has_tag(ce32, DIGIT_TAG) {
                    self.backward_num_code_points(1);
                    break;
                }
                if self.num_cp_fwd > 0 {
                    self.num_cp_fwd -= 1;
                }
            }
        }
        let mut pos = 0;
        loop {
            while pos < digits.len() - 1 && digits[pos] == 0 {
                pos += 1;
            }
            let segment = (digits.len() - pos).min(254);
            self.append_numeric_segment_ces(&digits[pos..pos + segment]);
            pos += segment;
            if pos >= digits.len() {
                break;
            }
        }
    }

    fn append_numeric_segment_ces(&mut self, digits: &[u8]) {
        let numeric_primary = self.data.numeric_primary;
        let mut length = digits.len();
        if length <= 7 {
            let mut value: i32 = digits[0] as i32;
            for &d in &digits[1..] {
                value = value * 10 + d as i32;
            }
            let mut first_byte = 2;
            let mut num_bytes = 74;
            if value < num_bytes {
                self.ces
                    .push(make_ce(numeric_primary | (((first_byte + value) as u32) << 16)));
                return;
            }
            value -= num_bytes;
            first_byte += num_bytes;
            num_bytes = 40;
            if value < num_bytes * 254 {
                self.ces.push(make_ce(
                    numeric_primary | (((first_byte + value / 254) as u32) << 16) | (((2 + value % 254) as u32) << 8),
                ));
                return;
            }
            value -= num_bytes * 254;
            first_byte += num_bytes;
            num_bytes = 16;
            if value < num_bytes * 254 * 254 {
                let mut primary = numeric_primary | (2 + value % 254) as u32;
                value /= 254;
                primary |= ((2 + value % 254) as u32) << 8;
                value /= 254;
                primary |= ((first_byte + value % 254) as u32) << 16;
                self.ces.push(make_ce(primary));
                return;
            }
        }
        let num_pairs = length.div_ceil(2) as u32;
        let mut primary = numeric_primary | ((132 - 4 + num_pairs) << 16);
        while length >= 2 && digits[length - 1] == 0 && digits[length - 2] == 0 {
            length -= 2;
        }
        let (mut pair, mut pos) = if length & 1 == 1 {
            (digits[0] as u32, 1)
        } else {
            (digits[0] as u32 * 10 + digits[1] as u32, 2)
        };
        pair = 11 + 2 * pair;
        let mut shift: i32 = 8;
        while pos < length {
            if shift == 0 {
                primary |= pair;
                self.ces.push(make_ce(primary));
                primary = numeric_primary;
                shift = 16;
            } else {
                primary |= pair << shift;
                shift -= 8;
            }
            pair = 11 + 2 * (digits[pos] as u32 * 10 + digits.get(pos + 1).copied().unwrap_or(0) as u32);
            pos += 2;
        }
        primary |= (pair - 1) << shift;
        self.ces.push(make_ce(primary));
    }
}

// ---- comparison (collationcompare.cpp) --------------------------------------------------------------------------

/// The text a string is collated as: NFD, with Hangul syllables kept whole as ICU's iterator reads them.
pub fn collation_text(s: &str) -> Vec<u16> {
    let mut out: Vec<u16> = Vec::with_capacity(s.len());
    if s.chars().all(|c| (c as u32) < 0x300) {
        for c in s.chars() {
            push_cp(&mut out, c as i32);
        }
        return out;
    }
    // Decompose everything but Hangul syllables, then order each run of combining marks.
    let mut chars: Vec<u32> = Vec::with_capacity(s.len());
    for ch in s.chars() {
        let c = ch as u32;
        if (0xac00..=0xd7a3).contains(&c) {
            chars.push(c);
        } else {
            chars.extend(super::intl_norm::decompose(ch.encode_utf8(&mut [0; 4]), false));
        }
    }
    let mut i = 0;
    while i < chars.len() {
        if super::intl_norm::ccc(chars[i]) == 0 {
            i += 1;
            continue;
        }
        let start = i;
        while i < chars.len() && super::intl_norm::ccc(chars[i]) != 0 {
            i += 1;
        }
        if i - start > 1 {
            chars[start..i].sort_by_key(|&c| super::intl_norm::ccc(c));
        }
    }
    for c in chars {
        push_cp(&mut out, c as i32);
    }
    out
}

/// Two texts (from [`collation_text`]) compared as a collator with these settings compares them.
pub fn compare(t: &Tailoring, settings: &Settings, a: &[u16], b: &[u16]) -> Ordering {
    if a == b {
        return Ordering::Equal;
    }
    let numeric = (settings.options & NUMERIC) != 0;
    let mut left = Iter::new(t.data, a, numeric);
    let mut right = Iter::new(t.data, b, numeric);
    compare_up_to_quaternary(&mut left, &mut right, settings)
}

fn primary_of(it: &mut Iter, variable_top: u32, any_variable: &mut bool) -> u32 {
    const PRIMARY_ONLY: i64 = 0xffff_ffff_0000_0000u64 as i64;
    loop {
        let mut ce = it.next_ce();
        let mut p = (ce >> 32) as u32;
        if p < variable_top && p > MERGE_SEPARATOR_PRIMARY {
            // A variable CE: only its primary is kept, for the quaternary level, and the primary ignorables after it go.
            *any_variable = true;
            loop {
                it.set_current_ce(ce & PRIMARY_ONLY);
                loop {
                    ce = it.next_ce();
                    p = (ce >> 32) as u32;
                    if p == 0 {
                        it.set_current_ce(0);
                    } else {
                        break;
                    }
                }
                if !(p < variable_top && p > MERGE_SEPARATOR_PRIMARY) {
                    break;
                }
            }
        }
        if p != 0 {
            return p;
        }
    }
}

fn compare_up_to_quaternary(left: &mut Iter, right: &mut Iter, s: &Settings) -> Ordering {
    let options = s.options;
    let variable_top = if (options & ALTERNATE_MASK) == 0 {
        0
    } else {
        s.variable_top.wrapping_add(1)
    };
    let mut any_variable = false;
    loop {
        let lp = primary_of(left, variable_top, &mut any_variable);
        let rp = primary_of(right, variable_top, &mut any_variable);
        if lp != rp {
            let (lp, rp) = match &s.reorder {
                Some(r) => (r.reorder(lp), r.reorder(rp)),
                None => (lp, rp),
            };
            return lp.cmp(&rp);
        }
        if lp == NO_CE_PRIMARY {
            break;
        }
    }
    let strength = options >> STRENGTH_SHIFT;
    if strength >= SECONDARY {
        if (options & BACKWARD_SECONDARY) == 0 {
            let (mut li, mut ri) = (0, 0);
            loop {
                let mut ls;
                loop {
                    ls = (left.get_ce(li) as u32) >> 16;
                    li += 1;
                    if ls != 0 {
                        break;
                    }
                }
                let mut rs;
                loop {
                    rs = (right.get_ce(ri) as u32) >> 16;
                    ri += 1;
                    if rs != 0 {
                        break;
                    }
                }
                if ls != rs {
                    return ls.cmp(&rs);
                }
                if ls == NO_CE_WEIGHT16 {
                    break;
                }
            }
        } else {
            let (mut ls0, mut rs0) = (0usize, 0usize);
            loop {
                let mut ll = ls0;
                loop {
                    let p = (left.get_ce(ll) >> 32) as u32;
                    if p > MERGE_SEPARATOR_PRIMARY || p == 0 {
                        ll += 1;
                    } else {
                        break;
                    }
                }
                let mut rl = rs0;
                let mut p;
                loop {
                    p = (right.get_ce(rl) >> 32) as u32;
                    if p > MERGE_SEPARATOR_PRIMARY || p == 0 {
                        rl += 1;
                    } else {
                        break;
                    }
                }
                let (mut li, mut ri) = (ll, rl);
                loop {
                    let mut ls = 0u32;
                    while ls == 0 && li > ls0 {
                        li -= 1;
                        ls = (left.get_ce(li) as u32) >> 16;
                    }
                    let mut rs = 0u32;
                    while rs == 0 && ri > rs0 {
                        ri -= 1;
                        rs = (right.get_ce(ri) as u32) >> 16;
                    }
                    if ls != rs {
                        return ls.cmp(&rs);
                    }
                    if ls == 0 {
                        break;
                    }
                }
                if p == NO_CE_PRIMARY {
                    break;
                }
                ls0 = ll + 1;
                rs0 = rl + 1;
            }
        }
    }
    if (options & CASE_LEVEL) != 0 {
        let (mut li, mut ri) = (0, 0);
        loop {
            let (lc, ll32, rc);
            if strength == PRIMARY {
                let mut ce;
                let mut c;
                loop {
                    ce = left.get_ce(li);
                    li += 1;
                    c = ce as u32;
                    if !((ce >> 32) as u32 == 0 || c == 0) {
                        break;
                    }
                }
                ll32 = c;
                lc = c & 0xc000;
                loop {
                    ce = right.get_ce(ri);
                    ri += 1;
                    c = ce as u32;
                    if !((ce >> 32) as u32 == 0 || c == 0) {
                        break;
                    }
                }
                rc = c & 0xc000;
            } else {
                let mut c;
                loop {
                    c = left.get_ce(li) as u32;
                    li += 1;
                    if c > 0xffff {
                        break;
                    }
                }
                ll32 = c;
                lc = c & 0xc000;
                loop {
                    c = right.get_ce(ri) as u32;
                    ri += 1;
                    if c > 0xffff {
                        break;
                    }
                }
                rc = c & 0xc000;
            }
            if lc != rc {
                return if (options & UPPER_FIRST) == 0 {
                    lc.cmp(&rc)
                } else {
                    rc.cmp(&lc)
                };
            }
            if (ll32 >> 16) == NO_CE_WEIGHT16 {
                break;
            }
        }
    }
    if strength <= SECONDARY {
        return Ordering::Equal;
    }
    let tertiary_mask: u32 = if (options & (CASE_LEVEL | CASE_FIRST)) == CASE_FIRST {
        0xc000 | 0x3f3f
    } else {
        0x3f3f
    };
    let upper_first_tertiary = (options & (CASE_LEVEL | CASE_FIRST_AND_UPPER_MASK)) == CASE_FIRST_AND_UPPER_MASK;
    let (mut li, mut ri) = (0, 0);
    let mut any_quaternaries = 0u32;
    loop {
        let (mut ll32, mut lt);
        loop {
            ll32 = left.get_ce(li) as u32;
            li += 1;
            any_quaternaries |= ll32;
            lt = ll32 & tertiary_mask;
            if lt != 0 {
                break;
            }
        }
        let (mut rl32, mut rt);
        loop {
            rl32 = right.get_ce(ri) as u32;
            ri += 1;
            any_quaternaries |= rl32;
            rt = rl32 & tertiary_mask;
            if rt != 0 {
                break;
            }
        }
        if lt != rt {
            if upper_first_tertiary {
                if lt > NO_CE_WEIGHT16 {
                    if ll32 > 0xffff {
                        lt ^= 0xc000;
                    } else {
                        lt += 0x4000;
                    }
                }
                if rt > NO_CE_WEIGHT16 {
                    if rl32 > 0xffff {
                        rt ^= 0xc000;
                    } else {
                        rt += 0x4000;
                    }
                }
            }
            return lt.cmp(&rt);
        }
        if lt == NO_CE_WEIGHT16 {
            break;
        }
    }
    if strength <= TERTIARY {
        return Ordering::Equal;
    }
    if !any_variable && (any_quaternaries & 0xc0) == 0 {
        return Ordering::Equal;
    }
    let (mut li, mut ri) = (0, 0);
    loop {
        let mut lq;
        loop {
            let ce = left.get_ce(li);
            li += 1;
            lq = (ce as u32) & 0xffff;
            if lq <= NO_CE_WEIGHT16 {
                lq = (ce >> 32) as u32;
            } else {
                lq |= 0xffffff3f;
            }
            if lq != 0 {
                break;
            }
        }
        let mut rq;
        loop {
            let ce = right.get_ce(ri);
            ri += 1;
            rq = (ce as u32) & 0xffff;
            if rq <= NO_CE_WEIGHT16 {
                rq = (ce >> 32) as u32;
            } else {
                rq |= 0xffffff3f;
            }
            if rq != 0 {
                break;
            }
        }
        if lq != rq {
            let (lq, rq) = match &s.reorder {
                Some(r) => (r.reorder(lq), r.reorder(rq)),
                None => (lq, rq),
            };
            return lq.cmp(&rq);
        }
        if lq == NO_CE_PRIMARY {
            break;
        }
    }
    Ordering::Equal
}
