//! Unicode normalization (`String.prototype.normalize`, and the NFD text collation compares), as ICU 78.3 does it,
//! from the data of `intl_norm_data`.

use super::intl_norm_data as data;
use std::collections::HashMap;
use std::sync::OnceLock;

const S_BASE: u32 = 0xac00;
const L_BASE: u32 = 0x1100;
const V_BASE: u32 = 0x1161;
const T_BASE: u32 = 0x11a7;
const L_COUNT: u32 = 19;
const V_COUNT: u32 = 21;
const T_COUNT: u32 = 28;
const N_COUNT: u32 = V_COUNT * T_COUNT;
const S_COUNT: u32 = L_COUNT * N_COUNT;

/// A normalization form.
#[derive(Clone, Copy, PartialEq)]
pub enum Form {
    Nfc,
    Nfd,
    Nfkc,
    Nfkd,
}

impl Form {
    pub fn named(name: &str) -> Option<Form> {
        Some(match name {
            "NFC" => Form::Nfc,
            "NFD" => Form::Nfd,
            "NFKC" => Form::Nfkc,
            "NFKD" => Form::Nfkd,
            _ => return None,
        })
    }
}

fn parse_map(text: &'static str) -> HashMap<u32, Vec<u32>> {
    text.lines()
        .filter_map(|line| {
            let (cp, rest) = line.split_once(';')?;
            let cp = u32::from_str_radix(cp, 16).ok()?;
            let seq = rest
                .split(' ')
                .filter_map(|h| u32::from_str_radix(h, 16).ok())
                .collect();
            Some((cp, seq))
        })
        .collect()
}

fn canonical() -> &'static HashMap<u32, Vec<u32>> {
    static MAP: OnceLock<HashMap<u32, Vec<u32>>> = OnceLock::new();
    MAP.get_or_init(|| parse_map(data::NFD))
}

fn compatibility() -> &'static HashMap<u32, Vec<u32>> {
    static MAP: OnceLock<HashMap<u32, Vec<u32>>> = OnceLock::new();
    MAP.get_or_init(|| parse_map(data::NFKD))
}

fn compositions() -> &'static HashMap<(u32, u32), u32> {
    static MAP: OnceLock<HashMap<(u32, u32), u32>> = OnceLock::new();
    MAP.get_or_init(|| {
        data::COMPOSE
            .lines()
            .filter_map(|line| {
                let mut it = line.split(' ').filter_map(|h| u32::from_str_radix(h, 16).ok());
                Some(((it.next()?, it.next()?), it.next()?))
            })
            .collect()
    })
}

/// The canonical combining class of a code point, as a rank that keeps the classes' order; 0 for a starter.
pub fn ccc(c: u32) -> u8 {
    if c < 0x300 {
        return 0;
    }
    match data::CCC.binary_search_by(|&(first, last, _)| {
        if last < c {
            std::cmp::Ordering::Less
        } else if first > c {
            std::cmp::Ordering::Greater
        } else {
            std::cmp::Ordering::Equal
        }
    }) {
        Ok(i) => data::CCC[i].2,
        Err(_) => 0,
    }
}

/// The full decomposition of one code point appended to `out`.
fn decompose_into(c: u32, compat: bool, out: &mut Vec<u32>) {
    if (S_BASE..S_BASE + S_COUNT).contains(&c) {
        let s = c - S_BASE;
        out.push(L_BASE + s / N_COUNT);
        out.push(V_BASE + (s % N_COUNT) / T_COUNT);
        if !s.is_multiple_of(T_COUNT) {
            out.push(T_BASE + s % T_COUNT);
        }
        return;
    }
    if c < 0xc0 && !(compat && c >= 0xa0) {
        out.push(c);
        return;
    }
    let found = if compat {
        compatibility().get(&c).or_else(|| canonical().get(&c))
    } else {
        canonical().get(&c)
    };
    match found {
        Some(seq) => out.extend_from_slice(seq),
        None => out.push(c),
    }
}

/// The decomposition of a text, in canonical order.
pub fn decompose(text: &str, compat: bool) -> Vec<u32> {
    let mut out = Vec::with_capacity(text.len());
    for ch in text.chars() {
        decompose_into(ch as u32, compat, &mut out);
    }
    // Canonical ordering: each run of non-starters sorted, stably, by combining class.
    let mut i = 0;
    while i < out.len() {
        if ccc(out[i]) == 0 {
            i += 1;
            continue;
        }
        let start = i;
        while i < out.len() && ccc(out[i]) != 0 {
            i += 1;
        }
        if i - start > 1 {
            out[start..i].sort_by_key(|&c| ccc(c));
        }
    }
    out
}

/// The canonical composition of a decomposed text.
fn compose(chars: &mut Vec<u32>) {
    let table = compositions();
    let mut out: Vec<u32> = Vec::with_capacity(chars.len());
    let mut starter: Option<usize> = None;
    let mut last_cc: i32 = -1;
    for &c in chars.iter() {
        let cc = ccc(c) as i32;
        if let Some(si) = starter {
            let s = out[si];
            // Not blocked: nothing between, or everything between has a lower class.
            let blocked = last_cc != -1 && (last_cc >= cc || last_cc == 0);
            if !blocked || (si + 1 == out.len()) {
                let composed = if (L_BASE..L_BASE + L_COUNT).contains(&s)
                    && (V_BASE..V_BASE + V_COUNT).contains(&c)
                    && si + 1 == out.len()
                {
                    Some(S_BASE + ((s - L_BASE) * V_COUNT + (c - V_BASE)) * T_COUNT)
                } else if (S_BASE..S_BASE + S_COUNT).contains(&s)
                    && (s - S_BASE).is_multiple_of(T_COUNT)
                    && (T_BASE + 1..T_BASE + T_COUNT).contains(&c)
                    && si + 1 == out.len()
                {
                    Some(s + (c - T_BASE))
                } else {
                    table.get(&(s, c)).copied()
                };
                if let Some(p) = composed {
                    out[si] = p;
                    continue;
                }
            }
        }
        if cc == 0 {
            starter = Some(out.len());
            last_cc = -1;
        } else {
            last_cc = cc;
        }
        out.push(c);
    }
    *chars = out;
}

/// A text in a normalization form.
pub fn normalize(text: &str, form: Form) -> String {
    let compat = matches!(form, Form::Nfkc | Form::Nfkd);
    let mut chars = decompose(text, compat);
    if matches!(form, Form::Nfc | Form::Nfkc) {
        compose(&mut chars);
    }
    chars.into_iter().filter_map(char::from_u32).collect()
}
