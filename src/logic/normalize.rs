//! `String.prototype.normalize`: NFC, NFD, NFKC and NFKD (Unicode Standard Annex #15), from the tables in
//! `normalize_data`. Text that cannot change (ASCII for every form, and for NFC everything below U+0300) is given
//! back as it is.

use super::normalize_data::{CANONICAL, CANONICAL_POOL, CCC, COMPAT, COMPAT_POOL, COMPOSE};

/// One of the four normalization forms.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Form {
    Nfc,
    Nfd,
    Nfkc,
    Nfkd,
}

impl Form {
    pub fn of(name: &str) -> Option<Form> {
        Some(match name {
            "NFC" => Form::Nfc,
            "NFD" => Form::Nfd,
            "NFKC" => Form::Nfkc,
            "NFKD" => Form::Nfkd,
            _ => return None,
        })
    }
    fn compat(self) -> bool {
        matches!(self, Form::Nfkc | Form::Nfkd)
    }
    fn composed(self) -> bool {
        matches!(self, Form::Nfc | Form::Nfkc)
    }
}

const S_BASE: u32 = 0xac00;
const L_BASE: u32 = 0x1100;
const V_BASE: u32 = 0x1161;
const T_BASE: u32 = 0x11a7;
const L_COUNT: u32 = 19;
const V_COUNT: u32 = 21;
const T_COUNT: u32 = 28;
const N_COUNT: u32 = V_COUNT * T_COUNT;
const S_COUNT: u32 = L_COUNT * N_COUNT;

/// The rank of `c`'s canonical combining class; 0 for a starter.
pub(super) fn ccc(c: u32) -> u8 {
    if c < 0x300 {
        return 0;
    }
    CCC.binary_search_by_key(&c, |&(k, _)| k).map_or(0, |i| CCC[i].1)
}

fn decomposition(table: &'static [(u32, u16, u8)], pool: &'static [u32], c: u32) -> Option<&'static [u32]> {
    let i = table.binary_search_by_key(&c, |&(k, _, _)| k).ok()?;
    let (_, at, n) = table[i];
    Some(&pool[at as usize..at as usize + n as usize])
}

/// Appends the full decomposition of `c`.
pub(super) fn decompose(c: u32, compat: bool, out: &mut Vec<u32>) {
    if (S_BASE..S_BASE + S_COUNT).contains(&c) {
        let s = c - S_BASE;
        out.push(L_BASE + s / N_COUNT);
        out.push(V_BASE + (s % N_COUNT) / T_COUNT);
        if !s.is_multiple_of(T_COUNT) {
            out.push(T_BASE + s % T_COUNT);
        }
        return;
    }
    if c < 0xa0 {
        out.push(c);
        return;
    }
    let found = if compat {
        decomposition(COMPAT, COMPAT_POOL, c).or_else(|| decomposition(CANONICAL, CANONICAL_POOL, c))
    } else {
        decomposition(CANONICAL, CANONICAL_POOL, c)
    };
    match found {
        Some(d) => out.extend_from_slice(d),
        None => out.push(c),
    }
}

/// The primary composite of `a` and `b`, when there is one.
fn compose_pair(a: u32, b: u32) -> Option<u32> {
    if (L_BASE..L_BASE + L_COUNT).contains(&a) && (V_BASE..V_BASE + V_COUNT).contains(&b) {
        return Some(S_BASE + ((a - L_BASE) * V_COUNT + (b - V_BASE)) * T_COUNT);
    }
    if (S_BASE..S_BASE + S_COUNT).contains(&a)
        && (a - S_BASE).is_multiple_of(T_COUNT)
        && (T_BASE + 1..T_BASE + T_COUNT).contains(&b)
    {
        return Some(a + (b - T_BASE));
    }
    COMPOSE
        .binary_search_by(|&(x, y, _)| (x, y).cmp(&(a, b)))
        .ok()
        .map(|i| COMPOSE[i].2)
}

/// `s` in normalization form `form`.
/// `Ok(None)` when it is `s` already; `Err` with the UTF-16 length reached when the result would be longer than `limit`
/// code units, found while decomposing, before the text it expands to is held: one character can become eighteen.
pub fn normalize(s: &str, form: Form, limit: usize) -> Result<Option<String>, usize> {
    let Some(first) = s.bytes().position(|b| b >= 0x80) else {
        return Ok(None);
    };
    if form == Form::Nfc && s.chars().all(|c| (c as u32) < 0x300) {
        return Ok(None);
    }
    let compat = form.compat();
    // A composed form can come out shorter than its decomposition: that is held to a bound, the result to `limit`.
    let bound = if form.composed() {
        limit.saturating_mul(3)
    } else {
        limit
    };
    let mut cps: Vec<u32> = Vec::with_capacity(s.len());
    cps.extend(s[..first].bytes().map(u32::from));
    let mut units = first;
    for c in s[first..].chars() {
        let at = cps.len();
        decompose(c as u32, compat, &mut cps);
        units += cps[at..].iter().map(|&c| if c > 0xffff { 2 } else { 1 }).sum::<usize>();
        if units > bound {
            return Err(units);
        }
    }
    // Canonical order: each run of marks sorted, stably, by class.
    let mut i = 0;
    while i < cps.len() {
        if ccc(cps[i]) == 0 {
            i += 1;
            continue;
        }
        let start = i;
        while i < cps.len() && ccc(cps[i]) != 0 {
            i += 1;
        }
        cps[start..i].sort_by_key(|&c| ccc(c));
    }
    if form.composed() {
        cps = compose(&cps);
        let units = cps.iter().map(|&c| if c > 0xffff { 2 } else { 1 }).sum::<usize>();
        if units > limit {
            return Err(units);
        }
    }
    let out: String = cps.iter().filter_map(|&c| char::from_u32(c)).collect();
    Ok(if out == s { None } else { Some(out) })
}

/// The canonical composition of a decomposed, canonically ordered sequence.
fn compose(cps: &[u32]) -> Vec<u32> {
    let mut out: Vec<u32> = Vec::with_capacity(cps.len());
    let mut starter: Option<usize> = None;
    // The class of the last code point kept after the starter; 0 when there is none, or it is a starter.
    let mut last = 0u8;
    for &c in cps {
        let cc = ccc(c);
        if let Some(si) = starter {
            // `c` reaches the starter when nothing is between them, or everything between has a lower class.
            let adjacent = out.len() == si + 1;
            if adjacent || (last != 0 && last < cc) {
                if let Some(p) = compose_pair(out[si], c) {
                    out[si] = p;
                    continue;
                }
            }
        }
        if cc == 0 {
            starter = Some(out.len());
        }
        last = cc;
        out.push(c);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_expanding_string_is_refused_past_the_limit_while_it_decomposes() {
        // U+FDFA is eighteen code units in NFKD and NFKC; U+1D160 (four in NFD) is two units each.
        let s = "\u{fdfa}".repeat(1000);
        for form in [Form::Nfkd, Form::Nfkc] {
            assert_eq!(
                normalize(&s, form, 18_000).map(|o| o.map(|o| o.encode_utf16().count())),
                Ok(Some(18_000))
            );
            assert!(normalize(&s, form, 17_999).is_err());
        }
        let s = "\u{1d160}".repeat(1000);
        assert_eq!(
            normalize(&s, Form::Nfd, 6_000).map(|o| o.map(|o| o.encode_utf16().count())),
            Ok(Some(6_000))
        );
        assert_eq!(normalize(&s, Form::Nfd, 5_999), Err(6_000));
        assert_eq!(normalize("abc", Form::Nfkd, 1), Ok(None));
    }
}
