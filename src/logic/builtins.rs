//! JavaScript's built-in objects, as far as rendering code uses them: strings, numbers, arrays, objects,
//! `Math`, `JSON`, regular expressions, `Map`/`Set`, dates in UTC, `Proxy`, `Reflect`, and URI coding.
//! Anything a render reaches that is not here stops the render with a clear message instead of guessing.

use super::regexp::{Caps, Re};
use std::cell::RefCell;
use std::rc::Rc;

use super::interp::{to_i32, utf16_cmp, Ctl, Interp, R};
use super::value::{num_to_str, same_value_zero, strict_eq, Kind, Slot, O, V};

const STRING_LIST: &[&str] = &[
    "s.split",
    "s.trim",
    "s.trimStart",
    "s.trimEnd",
    "s.toLowerCase",
    "s.toUpperCase",
    "s.toLocaleLowerCase",
    "s.toLocaleUpperCase",
    "s.replace",
    "s.replaceAll",
    "s.startsWith",
    "s.endsWith",
    "s.includes",
    "s.indexOf",
    "s.lastIndexOf",
    "s.slice",
    "s.substring",
    "s.substr",
    "s.charAt",
    "s.charCodeAt",
    "s.codePointAt",
    "s.padStart",
    "s.padEnd",
    "s.repeat",
    "s.concat",
    "s.at",
    "s.match",
    "s.matchAll",
    "s.search",
    "s.localeCompare",
    "s.normalize",
    "s.toString",
    "s.valueOf",
];
const NUMBER_LIST: &[&str] = &[
    "n.toFixed",
    "n.toString",
    "n.toLocaleString",
    "n.toPrecision",
    "n.valueOf",
];
const ARRAY_LIST: &[&str] = &[
    "a.map",
    "a.filter",
    "a.forEach",
    "a.find",
    "a.findIndex",
    "a.findLast",
    "a.findLastIndex",
    "a.some",
    "a.every",
    "a.reduce",
    "a.reduceRight",
    "a.flatMap",
    "a.flat",
    "a.includes",
    "a.indexOf",
    "a.lastIndexOf",
    "a.join",
    "a.slice",
    "a.splice",
    "a.concat",
    "a.push",
    "a.pop",
    "a.shift",
    "a.unshift",
    "a.reverse",
    "a.sort",
    "a.keys",
    "a.values",
    "a.entries",
    "a.at",
    "a.fill",
    "a.toString",
    "a.toSorted",
    "a.toReversed",
    "a.with",
];
const OBJECT_LIST: &[&str] = &[
    "o.hasOwnProperty",
    "o.toString",
    "o.valueOf",
    "o.isPrototypeOf",
    "o.propertyIsEnumerable",
    "o.toLocaleString",
];
const FUNCTION_LIST: &[&str] = &["f.call", "f.apply", "f.bind", "f.toString"];
const MAP_LIST: &[&str] = &[
    "map.get",
    "map.set",
    "map.has",
    "map.delete",
    "map.clear",
    "map.keys",
    "map.values",
    "map.entries",
    "map.forEach",
];
const SET_LIST: &[&str] = &[
    "set.add",
    "set.has",
    "set.delete",
    "set.clear",
    "set.keys",
    "set.values",
    "set.entries",
    "set.forEach",
];
const REGEX_LIST: &[&str] = &["re.test", "re.exec", "re.toString"];
const SYMBOL_LIST: &[&str] = &["sym.toString", "sym.valueOf"];
const DATE_LIST: &[&str] = &[
    "d.getTime",
    "d.valueOf",
    "d.getFullYear",
    "d.getMonth",
    "d.getDate",
    "d.getDay",
    "d.getHours",
    "d.getMinutes",
    "d.getSeconds",
    "d.getMilliseconds",
    "d.getUTCFullYear",
    "d.getUTCMonth",
    "d.getUTCDate",
    "d.getUTCDay",
    "d.getUTCHours",
    "d.getUTCMinutes",
    "d.getUTCSeconds",
    "d.getTimezoneOffset",
    "d.toISOString",
    "d.toJSON",
    "d.toString",
    "d.toLocaleDateString",
    "d.toLocaleTimeString",
    "d.toLocaleString",
    "d.setDate",
    "d.setHours",
    "d.setMonth",
    "d.setFullYear",
    "d.setTime",
    "d.setMinutes",
    "d.setSeconds",
    "d.setMilliseconds",
];

static STRING: Methods = Methods::new(STRING_LIST);
static NUMBER: Methods = Methods::new(NUMBER_LIST);
static ARRAY: Methods = Methods::new(ARRAY_LIST);
static OBJECT: Methods = Methods::new(OBJECT_LIST);
static FUNCTION: Methods = Methods::new(FUNCTION_LIST);
static MAP: Methods = Methods::new(MAP_LIST);
static SET: Methods = Methods::new(SET_LIST);
static REGEX: Methods = Methods::new(REGEX_LIST);
static DATE: Methods = Methods::new(DATE_LIST);
static SYMBOL: Methods = Methods::new(SYMBOL_LIST);

/// The method lists of the built-in prototypes, as `builtins` names their members (`a.map`).
pub struct Lists {
    pub string: &'static [&'static str],
    pub number: &'static [&'static str],
    pub array: &'static [&'static str],
    pub object: &'static [&'static str],
    pub function: &'static [&'static str],
    pub map: &'static [&'static str],
    pub set: &'static [&'static str],
    pub regex: &'static [&'static str],
    pub date: &'static [&'static str],
}

pub fn lists() -> Lists {
    Lists {
        string: STRING_LIST,
        number: NUMBER_LIST,
        array: ARRAY_LIST,
        object: OBJECT_LIST,
        function: FUNCTION_LIST,
        map: MAP_LIST,
        set: SET_LIST,
        regex: REGEX_LIST,
        date: DATE_LIST,
    }
}

/// A method list indexed by its method part: every entry is `<prefix>.<method>`, the prefix without a dot, and the
/// first entry for a method is the one found, as a search of the list in order finds it.
struct Methods {
    list: &'static [&'static str],
    /// Bit `n` is set when a method name is `n` bytes long (bit 63: 63 or longer), so most keys that name no
    /// method, an object's own property read through it, are told apart without hashing them.
    lengths: u64,
    index: std::sync::OnceLock<foldhash::HashMap<&'static str, &'static str>>,
}

impl Methods {
    const fn new(list: &'static [&'static str]) -> Methods {
        let mut lengths = 0u64;
        let mut i = 0;
        while i < list.len() {
            let name = list[i].as_bytes();
            let mut dot = 0;
            while dot < name.len() && name[dot] != b'.' {
                dot += 1;
            }
            lengths |= 1 << length_bit(name.len().saturating_sub(dot + 1));
            i += 1;
        }
        Methods {
            list,
            lengths,
            index: std::sync::OnceLock::new(),
        }
    }
}

const fn length_bit(len: usize) -> usize {
    if len < 63 {
        len
    } else {
        63
    }
}

fn find(methods: &'static Methods, key: &str) -> Option<&'static str> {
    if methods.lengths & (1 << length_bit(key.len())) == 0 {
        return None;
    }
    let index = methods.index.get_or_init(|| {
        let mut index = foldhash::HashMap::default();
        for n in methods.list.iter().copied() {
            if let Some(dot) = n.find('.') {
                index.entry(&n[dot + 1..]).or_insert(n);
            }
        }
        index
    });
    index.get(key).copied()
}

/// Whether `name` is a built-in method read from a value: it keeps the value it was read from as `this`, which
/// `call`, `apply` and `bind` replace, as they do for any method.
fn is_method(name: &str) -> bool {
    matches!(name, "b.toString" | "b.valueOf")
        || [
            STRING_LIST,
            NUMBER_LIST,
            ARRAY_LIST,
            OBJECT_LIST,
            FUNCTION_LIST,
            MAP_LIST,
            SET_LIST,
            REGEX_LIST,
            DATE_LIST,
            SYMBOL_LIST,
        ]
        .iter()
        .any(|list| list.contains(&name))
}

/// The built-in method a value has under `key`, when it has one.
pub fn method_for(v: &V, key: &str) -> Option<&'static str> {
    match v {
        V::Str(_) => find(&STRING, key).or_else(|| find(&OBJECT, key)),
        V::Num(_) => find(&NUMBER, key).or_else(|| find(&OBJECT, key)),
        V::Bool(_) => match key {
            "toString" => Some("b.toString"),
            "valueOf" => Some("b.valueOf"),
            _ => find(&OBJECT, key),
        },
        V::Obj(o) => kind_method(&o.0.borrow().kind, key),
        _ => None,
    }
}

/// The built-in method an object of this kind has under `key`, when it has one.
#[inline]
pub fn kind_method(kind: &Kind, key: &str) -> Option<&'static str> {
    let own = match kind {
        Kind::Prim(p) => return method_for(p, key),
        Kind::Symbol(_) => find(&SYMBOL, key),
        // Their own prototype chains hold their members.
        Kind::Builtin(_) => return None,
        Kind::Array(_) => find(&ARRAY, key),
        Kind::Func(_) | Kind::Native(..) | Kind::Class(_) | Kind::Bound(..) => find(&FUNCTION, key),
        Kind::Map(_) => find(&MAP, key),
        Kind::Set(_) => find(&SET, key),
        Kind::Regex(..) => find(&REGEX, key),
        Kind::Date(_) => find(&DATE, key),
        _ => None,
    };
    own.or_else(|| find(&OBJECT, key))
}

pub fn date_to_string(t: f64) -> String {
    if t.is_nan() {
        return "Invalid Date".into();
    }
    let (y, mo, d, h, mi, s, _) = civil(t);
    const DAYS: [&str; 7] = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
    const MONTHS: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    let wd = weekday(t);
    format!(
        "{} {} {:02} {:04} {:02}:{:02}:{:02} GMT+0000 (Coordinated Universal Time)",
        DAYS[wd], MONTHS[mo as usize], d, y, h, mi, s
    )
}

fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146097 + doe - 719468
}

/// UTC calendar fields of a time value: year, month (0-11), day, hours, minutes, seconds, milliseconds.
fn civil(t: f64) -> (i64, i64, i64, i64, i64, i64, i64) {
    let ms = t as i64;
    let days = ms.div_euclid(86_400_000);
    let rem = ms.rem_euclid(86_400_000);
    let z = days + 719468;
    let era = if z >= 0 { z } else { z - 146096 } / 146097;
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + if m <= 2 { 1 } else { 0 };
    (
        y,
        m - 1,
        d,
        rem / 3_600_000,
        rem / 60_000 % 60,
        rem / 1000 % 60,
        rem % 1000,
    )
}

fn weekday(t: f64) -> usize {
    ((t as i64).div_euclid(86_400_000) + 4).rem_euclid(7) as usize
}

fn make_time(y: f64, mo: f64, d: f64, h: f64, mi: f64, s: f64, ms: f64) -> f64 {
    if [y, mo, d, h, mi, s, ms].iter().any(|x| !x.is_finite()) {
        return f64::NAN;
    }
    let ym = y + (mo / 12.0).floor();
    let mn = mo.rem_euclid(12.0);
    let days = days_from_civil(ym as i64, mn as i64 + 1, 1) as f64 + d - 1.0;
    days * 86_400_000.0 + h * 3_600_000.0 + mi * 60_000.0 + s * 1000.0 + ms
}

/// `Date.parse` for the ISO forms (`2026-12-06`, `2026-12-06T10:00:00.000Z`, with an offset).
fn parse_date(s: &str) -> f64 {
    // Compiled once: a page may parse a date for every item of a list.
    static DATE: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    let re = DATE.get_or_init(|| regex::Regex::new(r"^([+-]?\d{4,6})(?:-(\d{2})(?:-(\d{2}))?)?(?:([T ])(\d{2}):(\d{2})(?::(\d{2})(?:\.(\d{1,9}))?)?)?\s*(Z|[+-]\d{2}(?::?\d{2})?)?$").unwrap());
    let Some(c) = re.captures(s.trim()) else {
        return f64::NAN;
    };
    // An hours-only offset (`+00`, as Postgres writes it) is read by the legacy form with a space, not by ISO's `T`.
    if c.get(4).is_some_and(|t| t.as_str() == "T") && c.get(9).is_some_and(|z| z.as_str().len() == 3) {
        return f64::NAN;
    }
    let n = |i: usize, d: f64| c.get(i).map(|m| m.as_str().parse::<f64>().unwrap_or(d)).unwrap_or(d);
    let ms = c
        .get(8)
        .map(|m| {
            format!("{:0<3}", &m.as_str()[..m.as_str().len().min(3)])
                .parse::<f64>()
                .unwrap_or(0.0)
        })
        .unwrap_or(0.0);
    let mut t = make_time(
        n(1, 0.0),
        n(2, 1.0) - 1.0,
        n(3, 1.0),
        n(5, 0.0),
        n(6, 0.0),
        n(7, 0.0),
        ms,
    );
    if let Some(z) = c.get(9) {
        let z = z.as_str();
        if z != "Z" {
            let sign = if z.starts_with('-') { -1.0 } else { 1.0 };
            let digits: String = z[1..].chars().filter(|c| c.is_ascii_digit()).collect();
            let hh: f64 = digits[..2].parse().unwrap_or(0.0);
            let mm: f64 = digits.get(2..).and_then(|m| m.parse().ok()).unwrap_or(0.0);
            t -= sign * (hh * 3_600_000.0 + mm * 60_000.0);
        }
    }
    t
}

fn iso(t: f64) -> String {
    let (y, mo, d, h, mi, s, ms) = civil(t);
    let year = if (0..=9999).contains(&y) {
        format!("{y:04}")
    } else if y < 0 {
        format!("-{:06}", -y)
    } else {
        format!("+{y:06}")
    };
    format!("{year}-{:02}-{:02}T{:02}:{:02}:{:02}.{:03}Z", mo + 1, d, h, mi, s, ms)
}

/// A JavaScript pattern in the syntax of Rust's `regex`: flags as inline groups, `\d`/`\w`/`\b` kept to
/// ASCII as JavaScript has them. Lookaround and back-references do not exist there: such a pattern is refused.
pub fn js_regex(src: &str, flags: &str) -> Result<String, String> {
    let mut out = String::with_capacity(src.len() + 8);
    let inline: String = flags.chars().filter(|c| matches!(c, 'i' | 'm' | 's')).collect();
    if !inline.is_empty() {
        out.push_str(&format!("(?{inline})"));
    }
    let chars: Vec<char> = src.chars().collect();
    let mut i = 0;
    let mut in_class = false;
    // Whether the last item of the current class was a set (`\s`, `\w`, `\d`): a `-` beside one is literal.
    let mut after_set = false;
    let is_set = |c: Option<&char>| matches!(c, Some('d' | 'D' | 'w' | 'W' | 's' | 'S'));
    while i < chars.len() {
        let c = chars[i];
        if in_class && c == '-' && (after_set || (chars.get(i + 1) == Some(&'\\') && is_set(chars.get(i + 2)))) {
            out.push_str("\\-");
            after_set = false;
            i += 1;
            continue;
        }
        if c == '\\' && i + 1 < chars.len() {
            let n = chars[i + 1];
            after_set = in_class && is_set(Some(&n));
            match n {
                'd' => out.push_str(if in_class { "0-9" } else { "[0-9]" }),
                'D' => out.push_str(if in_class { "&&[^0-9]" } else { "[^0-9]" }),
                'w' => out.push_str(if in_class { "A-Za-z0-9_" } else { "[A-Za-z0-9_]" }),
                'W' => out.push_str("[^A-Za-z0-9_]"),
                'b' if !in_class => out.push_str("(?-u:\\b)"),
                'B' if !in_class => out.push_str("(?-u:\\B)"),
                '/' => out.push('/'),
                '1'..='9' if !in_class => return Err(format!("back-reference in /{src}/")),
                'u' if chars.get(i + 2) == Some(&'{') => {
                    let end = chars[i..]
                        .iter()
                        .position(|&c| c == '}')
                        .map(|p| p + i)
                        .ok_or("bad \\u{}")?;
                    out.push_str("\\x{");
                    out.extend(&chars[i + 3..end]);
                    out.push('}');
                    i = end + 1;
                    continue;
                }
                'u' => {
                    out.push_str("\\x{");
                    out.extend(chars.iter().skip(i + 2).take(4));
                    out.push('}');
                    i += 6;
                    continue;
                }
                'c' => return Err(format!("control escape in /{src}/")),
                _ => {
                    out.push('\\');
                    out.push(n);
                }
            }
            i += 2;
            continue;
        }
        if in_class {
            after_set = false;
            if c == ']' {
                in_class = false;
            }
            if c == '[' {
                out.push_str("\\[");
                i += 1;
                continue;
            }
            out.push(c);
            i += 1;
            continue;
        }
        match c {
            '[' => {
                in_class = true;
                out.push('[');
                if chars.get(i + 1) == Some(&']') {
                    // `[]` matches nothing; `[^]` matches anything.
                    out.pop();
                    out.push_str("[^\\x{0}-\\x{10FFFF}]");
                    in_class = false;
                    i += 2;
                    continue;
                }
                if chars.get(i + 1) == Some(&'^') && chars.get(i + 2) == Some(&']') {
                    out.pop();
                    out.push_str("(?s:.)");
                    in_class = false;
                    i += 3;
                    continue;
                }
            }
            '(' if chars.get(i + 1) == Some(&'?') => {
                let look: String = chars.iter().skip(i + 2).take(2).collect();
                if look.starts_with('=') || look.starts_with('!') || look == "<=" || look == "<!" {
                    return Err(format!("lookaround in /{src}/"));
                }
                out.push(c);
            }
            '$' if !flags.contains('m') => out.push_str("\\z"),
            _ => out.push(c),
        }
        i += 1;
    }
    Ok(out)
}

/// JavaScript's own limits on string and array length (V8's string limit), so data cannot make a render
/// allocate without bound.
pub const MAX_STRING: usize = (1 << 29) - 24;
pub const MAX_ARRAY: usize = u32::MAX as usize;
const REGEX_CACHE_LIMIT: usize = 512;

/// The byte two hex digits at `at` stand for, if they are there.
pub fn hex_byte(bytes: &[u8], at: usize) -> Option<u8> {
    let digit = |b: u8| (b as char).to_digit(16);
    let hi = digit(*bytes.get(at)?)?;
    let lo = digit(*bytes.get(at + 1)?)?;
    Some((hi * 16 + lo) as u8)
}

thread_local! {
    static REGEX_CACHE: RefCell<foldhash::HashMap<String, Rc<Re>>> = RefCell::new(foldhash::HashMap::default());
}

fn utf16_index(s: &str, byte: usize) -> usize {
    // Counted from the bytes without decoding: every byte that starts a character is one unit, and a character of
    // four bytes is two (a surrogate pair). The loop has no branches, so it runs many bytes at a time.
    s.as_bytes()[..byte]
        .iter()
        .map(|&b| usize::from(b & 0xc0 != 0x80) + usize::from(b >= 0xf0))
        .sum()
}
fn byte_index(s: &str, unit: usize) -> usize {
    if unit <= s.len() && s.as_bytes()[..unit].is_ascii() {
        return unit;
    }
    let mut count = 0;
    for (b, c) in s.char_indices() {
        if count >= unit {
            return b;
        }
        count += c.len_utf16();
    }
    s.len()
}
fn units(s: &str) -> Vec<u16> {
    s.encode_utf16().collect()
}
fn from_units(u: &[u16]) -> V {
    V::Str(Rc::from(String::from_utf16_lossy(u)))
}

/// `@emotion/hash`: MurmurHash2 over each UTF-16 unit's low byte, written in base 36. Its JavaScript multiplies in
/// halves and lets the bitwise operators reduce the sums to 32 bits, which is a wrapping 32-bit multiply.
pub fn emotion_hash(s: &str) -> String {
    const M: u32 = 0x5bd1_e995;
    let units: Vec<u32> = s.encode_utf16().map(|u| u32::from(u) & 0xff).collect();
    let mut h: u32 = 0;
    let whole = units.len() / 4 * 4;
    let mut i = 0;
    while i < whole {
        let mut k = units[i] | (units[i + 1] << 8) | (units[i + 2] << 16) | (units[i + 3] << 24);
        k = k.wrapping_mul(M);
        k ^= k >> 24;
        h = k.wrapping_mul(M) ^ h.wrapping_mul(M);
        i += 4;
    }
    let rest = &units[whole..];
    if rest.len() >= 3 {
        h ^= rest[2] << 16;
    }
    if rest.len() >= 2 {
        h ^= rest[1] << 8;
    }
    if !rest.is_empty() {
        h ^= rest[0];
        h = h.wrapping_mul(M);
    }
    h ^= h >> 13;
    h = h.wrapping_mul(M);
    h ^= h >> 15;
    let mut n = h;
    let mut out = Vec::new();
    loop {
        out.push(b"0123456789abcdefghijklmnopqrstuvwxyz"[(n % 36) as usize]);
        n /= 36;
        if n == 0 {
            break;
        }
    }
    out.reverse();
    String::from_utf8(out).unwrap_or_default()
}

/// JavaScript's `Number.prototype.toFixed`: the exact decimal expansion rounded half up.
pub fn to_fixed(x: f64, digits: usize) -> String {
    if !x.is_finite() {
        return num_to_str(x);
    }
    if x.abs() >= 1e21 {
        return num_to_str(x);
    }
    let long = format!("{:.*}", digits + 30, x.abs());
    let (int, frac) = long.split_once('.').unwrap_or((&long, ""));
    let mut digits_v: Vec<u8> = int.bytes().chain(frac.bytes().take(digits)).map(|b| b - b'0').collect();
    let next = frac.as_bytes().get(digits).map(|b| b - b'0').unwrap_or(0);
    if next >= 5 {
        let mut i = digits_v.len();
        loop {
            if i == 0 {
                digits_v.insert(0, 1);
                break;
            }
            i -= 1;
            if digits_v[i] == 9 {
                digits_v[i] = 0;
            } else {
                digits_v[i] += 1;
                break;
            }
        }
    }
    let s: String = digits_v.iter().map(|d| (d + b'0') as char).collect();
    let split = s.len() - digits;
    let body = if digits == 0 {
        s
    } else {
        format!("{}.{}", &s[..split], &s[split..])
    };
    // A negative number keeps its sign even when it rounds to zero: `(-0.0001).toFixed(3)` is "-0.000".
    if x < 0.0 {
        format!("-{body}")
    } else {
        body
    }
}

fn group(int: &str, sep: &str) -> String {
    let mut out = String::new();
    for (i, c) in int.chars().enumerate() {
        if i > 0 && (int.len() - i).is_multiple_of(3) {
            out.push_str(sep);
        }
        out.push(c);
    }
    out
}

impl<'p> Interp<'p> {
    /// A built-in method without the value it was read from, so the `this` it is called with is the one used.
    fn unbound(&self, f: &V) -> V {
        if let V::Obj(o) = f {
            if let Kind::Native(n, Some(_)) = &o.0.borrow().kind {
                if is_method(n) {
                    return V::Obj(O::new(Kind::Native(n, None), None));
                }
            }
        }
        f.clone()
    }

    pub fn global_value(&self, n: &str) -> V {
        match n {
            "undefined" => V::Undef,
            "NaN" => V::Num(f64::NAN),
            "Infinity" => V::Num(f64::INFINITY),
            "globalThis" => V::Obj(self.global_this.clone()),
            "Array" => self.native("Array"),
            "Function" => self.native("Function"),
            "Object" => self.native("Object"),
            "String" => self.native("String"),
            "Number" => self.native("Number"),
            "Boolean" => self.native("Boolean"),
            "Math" => self.native("Math"),
            "JSON" => self.native("JSON"),
            "Date" => self.native("Date"),
            "RegExp" => self.native("RegExp"),
            "Map" => self.native("Map"),
            "Set" => self.native("Set"),
            "WeakMap" => self.native("WeakMap"),
            "WeakSet" => self.native("WeakSet"),
            "Symbol" => self.native("Symbol"),
            "Error" => self.native("Error"),
            "TypeError" => self.native("TypeError"),
            "RangeError" => self.native("RangeError"),
            "ReferenceError" => self.native("ReferenceError"),
            "SyntaxError" => self.native("SyntaxError"),
            "EvalError" => self.native("EvalError"),
            "URIError" => self.native("URIError"),
            "AggregateError" => self.native("AggregateError"),
            "Promise" => self.native("Promise"),
            "Reflect" => self.native("Reflect"),
            "Proxy" => self.native("Proxy"),
            "Intl" => self.native("Intl"),
            "URL" => self.native("URL"),
            "URLSearchParams" => self.native("URLSearchParams"),
            "console" => self.native("console"),
            "encodeURIComponent" => self.native("encodeURIComponent"),
            "decodeURIComponent" => self.native("decodeURIComponent"),
            "encodeURI" => self.native("encodeURI"),
            "decodeURI" => self.native("decodeURI"),
            "parseInt" => self.native("parseInt"),
            "parseFloat" => self.native("parseFloat"),
            "isNaN" => self.native("isNaN"),
            "isFinite" => self.native("isFinite"),
            "@emotion/hash" => self.native("@emotion/hash"),
            _ => V::Undef,
        }
    }

    /// The server's environment: no browser objects; `process.env` is what the host gives.
    /// `readFileSync` of a file a module shipped beside itself, named by a `file:` URL made from `import.meta.url`.
    /// Only the files the build shipped with the program can be read, and only as text.
    fn fs_native(&self, name: &str, args: &[V]) -> R<V> {
        if name != "fs.readFileSync" {
            return self.unsupported(name);
        }
        let target = args.first().cloned().unwrap_or(V::Undef);
        let href = match &target {
            V::Obj(o) => match o.own("@@href") {
                Some(Slot::Data(V::Str(s))) => s.to_string(),
                _ => return self.unsupported("readFileSync of something that is not a file: URL"),
            },
            v => self.to_str(v)?.to_string(),
        };
        let text = match args.get(1) {
            Some(V::Str(e)) => e.to_ascii_lowercase(),
            Some(V::Obj(o)) => match o.own("encoding") {
                Some(Slot::Data(V::Str(e))) => e.to_ascii_lowercase(),
                _ => String::new(),
            },
            _ => String::new(),
        };
        if text != "utf8" && text != "utf-8" {
            return self.unsupported("readFileSync without a text encoding");
        }
        let Some(path) = href.strip_prefix("file:///") else {
            return self.unsupported(format!(
                "readFileSync of {href}: only files beside the program's modules"
            ));
        };
        let path = super::url::percent_decode(path);
        match self.prog.read_file(&path) {
            Ok(t) => Ok(V::Str(Rc::from(t))),
            Err(e) => Err(Ctl::Throw(self.error("Error", &format!("ENOENT: {e}")))),
        }
    }

    pub fn host_value(&self, n: &str) -> V {
        match n {
            "queueMicrotask" => self.native("queueMicrotask"),
            "node:fs#readFileSync" | "fs#readFileSync" => self.native("fs.readFileSync"),
            "process" => {
                let p = O::new(Kind::Plain, None);
                p.set_own("env", self.env.clone());
                V::Obj(p)
            }
            _ => V::Undef,
        }
    }

    pub fn regex(&self, src: &str, flags: &str) -> R<V> {
        self.regex_from(src, flags, false)
    }

    /// `trusted`: the pattern is written in the program's own code. Only such a pattern may run on the
    /// backtracking engine; a pattern built from data runs in linear time or is refused.
    pub fn regex_from(&self, src: &str, flags: &str, trusted: bool) -> R<V> {
        let key = format!("{}{flags}/{src}", if trusted { "t" } else { "d" });
        let cached = REGEX_CACHE.with(|c| c.borrow().get(&key).cloned());
        let re = match cached {
            Some(r) => r,
            None => {
                // Patterns can come from data (`new RegExp(text)`): each is bounded in size, and so is the cache.
                let r = match js_regex(src, flags) {
                    Ok(t) => match regex::RegexBuilder::new(&t)
                        .size_limit(1 << 20)
                        .dfa_size_limit(1 << 20)
                        .build()
                    {
                        Ok(r) => Rc::new(Re::linear(r)),
                        Err(e) => return self.unsupported(format!("regular expression /{src}/{flags}: {e}")),
                    },
                    // Lookaround and back-references: JavaScript's own semantics, on the backtracking engine.
                    Err(e) if trusted && (e.starts_with("lookaround") || e.starts_with("back-reference")) => {
                        match Re::full(src, flags) {
                            Ok(r) => Rc::new(r),
                            Err(e) => {
                                return Err(Ctl::Throw(self.error(
                                    "SyntaxError",
                                    &format!("Invalid regular expression: /{src}/{flags}: {e}"),
                                )))
                            }
                        }
                    }
                    Err(e) => return self.unsupported(format!("regular expression: {e}")),
                };
                REGEX_CACHE.with(|c| {
                    let mut c = c.borrow_mut();
                    if c.len() >= REGEX_CACHE_LIMIT {
                        c.clear();
                    }
                    c.insert(key, r.clone());
                });
                r
            }
        };
        Ok(V::Obj(O::new(Kind::Regex(re, Rc::from(src), Rc::from(flags), 0), None)))
    }

    /// The prototype an error of the built-in type `name` has: its `constructor`, and `Error.prototype` above it.
    pub fn error_prototype(&self, name: &str) -> Option<O> {
        let n = *super::intrinsics::ERROR_TYPES.iter().find(|n| **n == name)?;
        self.native_static(n, "prototype")
            .ok()
            .flatten()
            .and_then(|v| v.obj().cloned())
    }

    pub fn native_static(&self, n: &'static str, key: &str) -> R<Option<V>> {
        use std::f64::consts as c;
        if n.starts_with("React") {
            return self.react_static(n, key);
        }
        // The prototype of an error type, so a class can extend it (`class ColorError extends Error`); the
        // constructor's `super(message)` sets the instance's message, name and stack.
        if key == "prototype" {
            let proto: Option<&'static str> = match n {
                "Error" => Some("Error.prototype"),
                "TypeError" => Some("TypeError.prototype"),
                "RangeError" => Some("RangeError.prototype"),
                "ReferenceError" => Some("ReferenceError.prototype"),
                "SyntaxError" => Some("SyntaxError.prototype"),
                "EvalError" => Some("EvalError.prototype"),
                "URIError" => Some("URIError.prototype"),
                "AggregateError" => Some("AggregateError.prototype"),
                _ => None,
            };
            if let Some(id) = proto {
                if let Some(v) = self.natives.borrow().get(id) {
                    return Ok(Some(v.clone()));
                }
                let parent = if n == "Error" {
                    None
                } else {
                    self.error_prototype("Error")
                };
                let p = O::new(Kind::Plain, parent);
                let v = V::Obj(p.clone());
                self.natives.borrow_mut().insert(id, v.clone());
                p.set_own("constructor", self.native(n));
                p.set_own("name", V::str(n));
                p.set_own("message", V::str(""));
                if n == "Error" {
                    p.set_own("toString", self.native("e.toString"));
                }
                for k in ["constructor", "name", "message", "toString"] {
                    p.hide(k);
                }
                return Ok(Some(v));
            }
        }
        if key == "length" {
            if let Some(len) = super::intrinsics::native_length(n) {
                return Ok(Some(V::Num(len as f64)));
            }
        }
        // A built-in function's name: `TypeError.name`, `[].push.name`.
        if key == "name" && !n.contains("prototype") {
            if let Some(name) = n
                .rsplit('.')
                .next()
                .filter(|s| s.chars().next().is_some_and(char::is_alphabetic))
            {
                return Ok(Some(V::str(name)));
            }
        }
        let constant = match (n, key) {
            ("Math", "PI") => Some(c::PI),
            ("Math", "E") => Some(c::E),
            ("Math", "LN2") => Some(c::LN_2),
            ("Math", "LN10") => Some(c::LN_10),
            ("Math", "SQRT2") => Some(c::SQRT_2),
            ("Number", "MAX_SAFE_INTEGER") => Some(9007199254740991.0),
            ("Number", "MIN_SAFE_INTEGER") => Some(-9007199254740991.0),
            ("Number", "EPSILON") => Some(f64::EPSILON),
            ("Number", "MAX_VALUE") => Some(f64::MAX),
            ("Number", "MIN_VALUE") => Some(5e-324),
            ("Number", "POSITIVE_INFINITY") => Some(f64::INFINITY),
            ("Number", "NEGATIVE_INFINITY") => Some(f64::NEG_INFINITY),
            ("Number", "NaN") => Some(f64::NAN),
            _ => None,
        };
        if let Some(x) = constant {
            return Ok(Some(V::Num(x)));
        }
        if n == "Symbol"
            && matches!(
                key,
                "iterator" | "asyncIterator" | "toPrimitive" | "toStringTag" | "hasInstance"
            )
        {
            return Ok(Some(V::Obj(O::new(
                Kind::Symbol(Rc::from(format!("Symbol.{key}"))),
                None,
            ))));
        }
        let full: Option<&'static str> = match (n, key) {
            ("Array", "isArray") => Some("Array.isArray"),
            ("Array", "from") => Some("Array.from"),
            ("Array", "of") => Some("Array.of"),
            ("Array", "prototype") => Some("Array.prototype"),
            ("Function", "prototype") => Some("Function.prototype"),
            ("Function.prototype", "call") => Some("f.call"),
            ("Function.prototype", "apply") => Some("f.apply"),
            ("Function.prototype", "bind") => Some("f.bind"),
            ("Function.prototype", "toString") => Some("f.toString"),
            ("Object", "prototype") => Some("Object.prototype"),
            ("Object.prototype", "hasOwnProperty") => Some("o.hasOwnProperty"),
            ("Object.prototype", "toString") => Some("o.toString"),
            ("Object.prototype", "propertyIsEnumerable") => Some("o.propertyIsEnumerable"),
            ("Object.prototype", "isPrototypeOf") => Some("o.isPrototypeOf"),
            ("Number", "isFinite") => Some("Number.isFinite"),
            ("Number", "isNaN") => Some("Number.isNaN"),
            ("Number", "isInteger") => Some("Number.isInteger"),
            ("Number", "isSafeInteger") => Some("Number.isSafeInteger"),
            ("Number", "parseFloat") => Some("parseFloat"),
            ("Number", "parseInt") => Some("parseInt"),
            ("String", "fromCharCode") => Some("String.fromCharCode"),
            ("String", "fromCodePoint") => Some("String.fromCodePoint"),
            ("Date", "now") => Some("Date.now"),
            ("URL", "canParse") => Some("URL.canParse"),
            ("Date", "parse") => Some("Date.parse"),
            ("Date", "UTC") => Some("Date.UTC"),
            ("Symbol", "for") => Some("Symbol.for"),
            ("Intl", "getCanonicalLocales") => Some("Intl.getCanonicalLocales"),
            ("Intl", "DisplayNames") => Some("Intl.DisplayNames"),
            ("Intl", "Locale") => Some("Intl.Locale"),
            ("console", _) => Some("console.log"),
            ("Promise", "resolve") => Some("Promise.resolve"),
            ("Promise", "reject") => Some("Promise.reject"),
            ("Promise", "all") => Some("Promise.all"),
            ("Promise", "allSettled") => Some("Promise.allSettled"),
            ("Promise", "race") => Some("Promise.race"),
            ("Promise", "any") => Some("Promise.any"),
            ("Promise", "prototype") => return Ok(Some(V::Obj(self.promise_prototype()))),
            ("Error", "captureStackTrace") => Some("console.log"),
            ("Array.prototype", m) => find(&ARRAY, m),
            _ => None,
        };
        Ok(full.map(|f| self.native(f)))
    }

    /// The `cause` an error's options give it.
    fn error_options(&self, e: &V, options: &V) -> R<()> {
        if let (V::Obj(o), V::Obj(_)) = (e, options) {
            if self.has_prop(options, "cause")? {
                o.set_own("cause", self.get_str(options, "cause")?);
                o.hide("cause");
            }
        }
        Ok(())
    }

    pub fn init_native_instance(&self, n: &'static str, inst: &V, args: &[V]) -> R<()> {
        match n {
            n if super::intrinsics::ERROR_TYPES.contains(&n) => {
                let msg = match args.first() {
                    Some(m) if !matches!(m, V::Undef) => V::Str(self.to_str(m)?),
                    _ => V::str(""),
                };
                if !matches!(args.first(), None | Some(V::Undef)) {
                    self.define(inst, "message", msg);
                }
                if !self.has(inst, "name") {
                    self.define(inst, "name", V::str(n));
                }
                self.define(inst, "stack", V::str(""));
                if let V::Obj(o) = inst {
                    o.hide("message");
                    o.hide("stack");
                }
                self.error_options(inst, args.get(1).unwrap_or(&V::Undef))?;
                Ok(())
            }
            "Object" => Ok(()),
            _ => self.init_react_instance(n, inst, args),
        }
    }

    pub fn construct_native(&self, n: &'static str, args: Vec<V>, _new_target: Option<V>) -> R<V> {
        let a = |i: usize| args.get(i).cloned().unwrap_or(V::Undef);
        Ok(match n {
            "Intl.DisplayNames" | "Intl.Locale" => return self.construct_intl(n, &args),
            "Object" => match a(0) {
                V::Undef | V::Null => V::Obj(O::new(Kind::Plain, None)),
                v => V::Obj(self.to_object(&v)?),
            },
            "Array" => match args.as_slice() {
                [V::Num(len)] => {
                    if *len < 0.0 || len.fract() != 0.0 || *len > MAX_ARRAY as f64 {
                        return Err(Ctl::Throw(self.error("RangeError", "Invalid array length")));
                    }
                    if *len > (1u32 << 20) as f64 {
                        return self.unsupported("new Array() with more than a million empty slots");
                    }
                    self.charge(*len as usize * 16)?;
                    self.array(vec![V::Undef; *len as usize])
                }
                _ => self.array(args),
            },
            "Map" | "WeakMap" => {
                let mut m: Vec<(V, V)> = Vec::new();
                if !a(0).is_nullish() {
                    for e in self.iterate(&a(0))? {
                        let k = self.get_str(&e, "0")?;
                        let v = self.get_str(&e, "1")?;
                        if let Some(slot) = m.iter_mut().find(|(x, _)| same_value_zero(x, &k)) {
                            slot.1 = v;
                        } else {
                            m.push((k, v));
                        }
                    }
                }
                let proto = (n == "WeakMap")
                    .then(|| self.native("WeakMap.prototype").obj().cloned())
                    .flatten();
                let o = O::new(Kind::Map(m), proto);
                if n == "WeakMap" {
                    super::value::Heap::weak_container(&o);
                }
                V::Obj(o)
            }
            "Set" | "WeakSet" => {
                let mut s: Vec<V> = Vec::new();
                if !a(0).is_nullish() {
                    for v in self.iterate(&a(0))? {
                        if !Interp::includes(&s, &v) {
                            s.push(v);
                        }
                    }
                }
                let proto = (n == "WeakSet")
                    .then(|| self.native("WeakSet.prototype").obj().cloned())
                    .flatten();
                let o = O::new(Kind::Set(s), proto);
                if n == "WeakSet" {
                    super::value::Heap::weak_container(&o);
                }
                V::Obj(o)
            }
            "Date" => {
                let t = match args.as_slice() {
                    [] => self.now.get(),
                    [V::Num(x)] => *x,
                    [V::Str(s)] => parse_date(s),
                    [V::Obj(o)] if matches!(o.0.borrow().kind, Kind::Date(_)) => o.0.borrow().kind_date(),
                    [single] => self.to_num(single)?,
                    many => {
                        let n: Vec<f64> = many.iter().map(|v| v.num()).collect();
                        let g = |i: usize, d: f64| n.get(i).copied().unwrap_or(d);
                        make_time(
                            g(0, 0.0),
                            g(1, 0.0),
                            g(2, 1.0),
                            g(3, 0.0),
                            g(4, 0.0),
                            g(5, 0.0),
                            g(6, 0.0),
                        )
                    }
                };
                V::Obj(O::new(Kind::Date(t), None))
            }
            "RegExp" => {
                // Copying an existing RegExp keeps its trust; a string is data.
                let (src, flags, trusted) = match a(0) {
                    V::Obj(o) if matches!(o.0.borrow().kind, Kind::Regex(..)) => {
                        let d = o.0.borrow();
                        let Kind::Regex(re, s, f, _) = &d.kind else {
                            unreachable!()
                        };
                        (s.to_string(), f.to_string(), re.is_full())
                    }
                    v => (self.to_str(&v)?.to_string(), String::new(), false),
                };
                let flags = match a(1) {
                    V::Undef => flags,
                    f => self.to_str(&f)?.to_string(),
                };
                self.regex_from(&src, &flags, trusted)?
            }
            "AggregateError" => {
                let errors = self.iterate(&a(0))?;
                let msg = match a(1) {
                    V::Undef => None,
                    m => Some(self.to_str(&m)?),
                };
                let e = self.error(n, msg.as_deref().unwrap_or(""));
                if let V::Obj(o) = &e {
                    if msg.is_none() {
                        o.0.borrow_mut().props.shift_remove("message");
                    }
                    o.set_own("errors", self.array(errors));
                    for k in ["message", "stack", "errors"] {
                        o.hide(k);
                    }
                }
                self.error_options(&e, &a(2))?;
                e
            }
            n if super::intrinsics::ERROR_TYPES.contains(&n) => {
                let msg = match a(0) {
                    V::Undef => None,
                    m => Some(self.to_str(&m)?),
                };
                let e = self.error(n, msg.as_deref().unwrap_or(""));
                if let V::Obj(o) = &e {
                    if msg.is_none() {
                        o.0.borrow_mut().props.shift_remove("message");
                    }
                    for k in ["message", "stack"] {
                        o.hide(k);
                    }
                }
                self.error_options(&e, &a(1))?;
                e
            }
            "Proxy" => {
                if !matches!(a(0), V::Obj(_)) || !matches!(a(1), V::Obj(_)) {
                    return self.type_error("Cannot create proxy with a non-object as target or handler");
                }
                V::Obj(O::new(Kind::Proxy(a(0), a(1)), None))
            }
            "URL" | "URLSearchParams" => self.construct_url(n, &args)?,
            "Promise" => self.construct_promise(&args)?,
            "Symbol" => return self.type_error("Symbol is not a constructor"),
            "String" => {
                let s = if args.is_empty() {
                    V::str("")
                } else {
                    V::Str(self.to_str(&a(0))?)
                };
                V::Obj(O::new(Kind::Prim(s), None))
            }
            "Number" => {
                let x = if args.is_empty() { 0.0 } else { self.to_num(&a(0))? };
                V::Obj(O::new(Kind::Prim(V::Num(x)), None))
            }
            "Boolean" => V::Obj(O::new(Kind::Prim(V::Bool(a(0).truthy())), None)),
            "Function" => return self.unsupported("new Function()"),
            _ => match self.construct_react_native(n, &args)? {
                Some(v) => v,
                None => return self.unsupported(format!("new {n}()")),
            },
        })
    }

    pub fn call_native(&self, name: &'static str, this: V, args: Vec<V>) -> R<V> {
        let a = |i: usize| args.get(i).cloned().unwrap_or(V::Undef);
        let prefix = match name.as_bytes().iter().position(|&b| b == b'.') {
            Some(dot) => &name[..dot],
            None => name,
        };
        match prefix {
            "s" => return self.string_method(name, &this, &args),
            "n" => return self.number_method(name, &this, &args),
            "a" => return self.array_method(name, &this, &args),
            "map" | "set" => return self.collection_method(name, &this, &args),
            "d" => return self.date_method(name, &this, &args),
            "re" if !name.starts_with("re.get.") => return self.regex_method(name, &this, &args),
            "React" | "ReactDOM" | "hook" => return self.react_native(name, &this, &args),
            "url" | "usp" => return self.url_method(name, &this, &args),
            "fs" => return self.fs_native(name, &args),
            "intl" => return self.intl_method(name, &this, &args),
            "promise" | "Promise" | "queueMicrotask" => return self.promise_native(name, &this, &args),
            "Object" | "Reflect" | "o" | "species" | "re" => {
                if let Some(v) = self.object_native(name, &this, &args)? {
                    return Ok(v);
                }
            }
            _ => {}
        }
        Ok(match name {
            "b.toString" | "b.valueOf" => {
                let b = match &this {
                    V::Bool(b) => *b,
                    V::Obj(o) => match &o.0.borrow().kind {
                        Kind::Prim(V::Bool(b)) => *b,
                        _ => {
                            return self.type_error(format!(
                                "Boolean.prototype.{} requires that 'this' be a Boolean",
                                &name[2..]
                            ))
                        }
                    },
                    _ => {
                        return self.type_error(format!(
                            "Boolean.prototype.{} requires that 'this' be a Boolean",
                            &name[2..]
                        ))
                    }
                };
                if name == "b.valueOf" {
                    V::Bool(b)
                } else {
                    V::str(if b { "true" } else { "false" })
                }
            }
            "e.toString" => {
                if !matches!(this, V::Obj(_)) {
                    return self.type_error("Error.prototype.toString called on a value that is not an object");
                }
                let name = match self.get_str(&this, "name")? {
                    V::Undef => Rc::from("Error"),
                    v => self.to_str(&v)?,
                };
                let msg = match self.get_str(&this, "message")? {
                    V::Undef => Rc::from(""),
                    v => self.to_str(&v)?,
                };
                V::Str(match (name.is_empty(), msg.is_empty()) {
                    (true, _) => msg,
                    (_, true) => name,
                    _ => Rc::from(format!("{name}: {msg}")),
                })
            }
            "sym.toString" | "sym.valueOf" | "sym.description" => {
                let sym = match &this {
                    V::Obj(o) if matches!(o.0.borrow().kind, Kind::Symbol(_)) => this.clone(),
                    V::Obj(o) => match &o.0.borrow().kind {
                        Kind::Prim(v @ V::Obj(_)) => v.clone(),
                        _ => return self.type_error("Symbol.prototype method called on a value that is not a symbol"),
                    },
                    _ => return self.type_error("Symbol.prototype method called on a value that is not a symbol"),
                };
                match name {
                    "sym.valueOf" => sym,
                    "sym.toString" => V::Str(self.symbol_text(sym.obj().expect("a symbol"))),
                    _ => match &sym.obj().expect("a symbol").0.borrow().kind {
                        Kind::Symbol(d) => {
                            let d = d
                                .strip_prefix("Symbol.")
                                .map_or_else(|| d.rsplit_once('#').map_or(&**d, |(x, _)| x), |_| &**d);
                            V::str(d)
                        }
                        _ => V::Undef,
                    },
                }
            }
            "o.toLocaleString" => V::Str(self.to_str(&this)?),
            "f.call" => {
                let mut rest = args.clone();
                let t = if rest.is_empty() { V::Undef } else { rest.remove(0) };
                return self.call(&self.unbound(&this), t, rest);
            }
            "f.apply" => {
                let list = if a(1).is_nullish() {
                    vec![]
                } else {
                    self.iterate(&a(1))?
                };
                return self.call(&self.unbound(&this), a(0), list);
            }
            "f.bind" => {
                let mut rest = args.clone();
                let t = if rest.is_empty() { V::Undef } else { rest.remove(0) };
                V::Obj(O::new(Kind::Bound(self.unbound(&this), t, rest), None))
            }
            "f.toString" => V::str("function () { [native code] }"),
            // `Function("return this")()`, the way older libraries find the global object; nothing else is compiled.
            "Function" => {
                let body = match args.last() {
                    Some(v) => self.to_str(v)?,
                    None => Rc::from(""),
                };
                if body.trim().trim_end_matches(';') != "return this" || args.len() > 1 {
                    return self.unsupported("the Function constructor compiling code");
                }
                let global = V::Obj(self.global_this.clone());
                V::Obj(O::new(Kind::Bound(self.native("f.globalThis"), global, vec![]), None))
            }
            "f.globalThis" => this,
            "Array" => self.construct_native("Array", args, None)?,
            "Array.isArray" => V::Bool(a(0).obj().map(|o| o.is_array()).unwrap_or(false)),
            "Array.of" => self.array(args),
            "Array.from" => {
                let src = a(0);
                let mut items = match &src {
                    V::Obj(o)
                        if !matches!(o.0.borrow().kind, Kind::Array(_) | Kind::Map(_) | Kind::Set(_))
                            && !self.has(&src, "@@Symbol.iterator") =>
                    {
                        let len = self.to_num(&self.get_str(&src, "length")?)?;
                        let len = if len.is_nan() { 0 } else { len as usize };
                        let mut v = Vec::with_capacity(len);
                        for i in 0..len {
                            v.push(self.get_str(&src, &i.to_string())?);
                        }
                        v
                    }
                    V::Undef | V::Null => return self.type_error("Array.from of undefined"),
                    _ => self.iterate(&src)?,
                };
                if !a(1).is_nullish() {
                    let f = a(1);
                    for (i, item) in items.iter_mut().enumerate() {
                        *item = self.call(&f, V::Undef, vec![item.clone(), V::Num(i as f64)])?;
                    }
                }
                self.array(items)
            }
            "Object.keys" => {
                let keys = match &a(0) {
                    V::Obj(o) => self.own_keys(o)?,
                    V::Str(s) => (0..s.encode_utf16().count()).map(|i| Rc::from(i.to_string())).collect(),
                    V::Undef | V::Null => return self.type_error("Cannot convert undefined or null to object"),
                    _ => vec![],
                };
                self.array(keys.into_iter().filter(|k| !k.starts_with("@@")).map(V::Str).collect())
            }
            "Object.values" | "Object.entries" => {
                let src = a(0);
                if src.is_nullish() {
                    return self.type_error("Cannot convert undefined or null to object");
                }
                let keys = match &src {
                    V::Obj(o) => self.own_keys(o)?,
                    _ => vec![],
                };
                let mut out = Vec::with_capacity(keys.len());
                for k in keys.into_iter().filter(|k| !k.starts_with("@@")) {
                    // An own data property is taken as it is; a getter, an item or a proxy is read.
                    let own = match &src {
                        V::Obj(o) if !matches!(o.0.borrow().kind, Kind::Proxy(..)) => {
                            match o.0.borrow().props.get(&k) {
                                Some(Slot::Data(v)) => Some(v.clone()),
                                _ => None,
                            }
                        }
                        _ => None,
                    };
                    let v = match own {
                        Some(v) => v,
                        None => self.get_str(&src, &k)?,
                    };
                    out.push(if name == "Object.values" {
                        v
                    } else {
                        self.array(vec![V::Str(k), v])
                    });
                }
                self.array(out)
            }
            "Object.assign" => {
                let target = a(0);
                let Some(t) = target.obj().cloned() else {
                    return self.type_error("Object.assign target");
                };
                for src in args.iter().skip(1) {
                    if !src.is_nullish() {
                        if let V::Obj(s) = src {
                            for k in s.keys() {
                                let v = self.get_str(src, &k)?;
                                self.set(&target, &k, v)?;
                            }
                        } else {
                            self.copy_props(src, &t)?;
                        }
                    }
                }
                target
            }
            "Object.fromEntries" => {
                let o = O::new(Kind::Plain, None);
                for e in self.iterate(&a(0))? {
                    let k = self.key(&self.get_str(&e, "0")?)?;
                    o.set_own(&k, self.get_str(&e, "1")?);
                }
                V::Obj(o)
            }
            "Object.is" => V::Bool(match (&a(0), &a(1)) {
                (V::Num(x), V::Num(y)) => {
                    (x.is_nan() && y.is_nan()) || (x == y && x.is_sign_negative() == y.is_sign_negative())
                }
                (x, y) => strict_eq(x, y),
            }),
            "String" => match a(0) {
                V::Obj(o) if matches!(o.0.borrow().kind, Kind::Symbol(_)) => V::Str(self.symbol_text(&o)),
                v if args.is_empty() => {
                    let _ = v;
                    V::str("")
                }
                v => V::Str(self.to_str(&v)?),
            },
            "String.fromCharCode" => {
                let u: Vec<u16> = args.iter().map(|v| v.num() as u32 as u16).collect();
                from_units(&u)
            }
            "String.fromCodePoint" => V::Str(Rc::from(
                args.iter()
                    .filter_map(|v| char::from_u32(v.num() as u32))
                    .collect::<String>(),
            )),
            "Number" => V::Num(if args.is_empty() { 0.0 } else { self.to_num(&a(0))? }),
            "Number.isFinite" => V::Bool(matches!(a(0), V::Num(n) if n.is_finite())),
            "Number.isNaN" => V::Bool(matches!(a(0), V::Num(n) if n.is_nan())),
            "Number.isInteger" => V::Bool(matches!(a(0), V::Num(n) if n.is_finite() && n.fract() == 0.0)),
            "Number.isSafeInteger" => {
                V::Bool(matches!(a(0), V::Num(n) if n.is_finite() && n.fract() == 0.0 && n.abs() <= 9007199254740991.0))
            }
            "Boolean" => V::Bool(a(0).truthy()),
            "isNaN" => V::Bool(self.to_num(&a(0))?.is_nan()),
            "isFinite" => V::Bool(self.to_num(&a(0))?.is_finite()),
            "parseFloat" => {
                let s = self.to_str(&a(0))?;
                let t = s.trim_start();
                static FLOAT: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
                let re = FLOAT.get_or_init(|| {
                    regex::Regex::new(r"^[+-]?(Infinity|\d+\.?\d*(?:[eE][+-]?\d+)?|\.\d+(?:[eE][+-]?\d+)?)").unwrap()
                });
                V::Num(
                    re.find(t)
                        .map(|m| {
                            if m.as_str().ends_with("Infinity") {
                                if m.as_str().starts_with('-') {
                                    f64::NEG_INFINITY
                                } else {
                                    f64::INFINITY
                                }
                            } else {
                                m.as_str().parse::<f64>().unwrap_or(f64::NAN)
                            }
                        })
                        .unwrap_or(f64::NAN),
                )
            }
            "@emotion/hash" => V::str(&emotion_hash(&self.to_str(&a(0))?)),
            "parseInt" => {
                let s = self.to_str(&a(0))?;
                let mut t = s.trim();
                let neg = t.starts_with('-');
                if t.starts_with('-') || t.starts_with('+') {
                    t = &t[1..];
                }
                let mut radix = match a(1) {
                    V::Undef => 0,
                    r => to_i32(self.to_num(&r)?) as u32,
                };
                if (radix == 0 || radix == 16) && (t.starts_with("0x") || t.starts_with("0X")) {
                    t = &t[2..];
                    radix = 16;
                }
                if radix == 0 {
                    radix = 10;
                }
                if !(2..=36).contains(&radix) {
                    return Ok(V::Num(f64::NAN));
                }
                let digits: String = t.chars().take_while(|c| c.is_digit(radix)).collect();
                if digits.is_empty() {
                    V::Num(f64::NAN)
                } else {
                    let mut n = 0f64;
                    for c in digits.chars() {
                        n = n * radix as f64 + c.to_digit(radix).unwrap() as f64;
                    }
                    V::Num(if neg { -n } else { n })
                }
            }
            "Math.max" | "Math.min" => {
                let mut r = if name == "Math.max" {
                    f64::NEG_INFINITY
                } else {
                    f64::INFINITY
                };
                for v in &args {
                    let n = self.to_num(v)?;
                    if n.is_nan() {
                        return Ok(V::Num(f64::NAN));
                    }
                    r = if name == "Math.max" { r.max(n) } else { r.min(n) };
                }
                V::Num(r)
            }
            "Math.round" => V::Num((self.to_num(&a(0))? + 0.5).floor()),
            "Math.random" => {
                return self.unsupported("Math.random while rendering (the output would differ every time)")
            }
            n if n.starts_with("Math.") => {
                let x = self.to_num(&a(0))?;
                let y = self.to_num(&a(1))?;
                V::Num(match n {
                    "Math.floor" => x.floor(),
                    "Math.ceil" => x.ceil(),
                    "Math.abs" => x.abs(),
                    "Math.pow" => x.powf(y),
                    "Math.sqrt" => x.sqrt(),
                    "Math.sign" => {
                        if x.is_nan() {
                            f64::NAN
                        } else if x == 0.0 {
                            x
                        } else {
                            x.signum()
                        }
                    }
                    "Math.trunc" => x.trunc(),
                    // 32-bit integer arithmetic, as the string hashes of style libraries use it.
                    "Math.imul" => super::interp::to_i32(x).wrapping_mul(super::interp::to_i32(y)) as f64,
                    "Math.clz32" => (super::interp::to_i32(x) as u32).leading_zeros() as f64,
                    "Math.fround" => x as f32 as f64,
                    "Math.log" => x.ln(),
                    "Math.log10" => x.log10(),
                    "Math.log2" => x.log2(),
                    "Math.exp" => x.exp(),
                    "Math.sin" => x.sin(),
                    "Math.cos" => x.cos(),
                    "Math.tan" => x.tan(),
                    "Math.asin" => x.asin(),
                    "Math.acos" => x.acos(),
                    "Math.atan" => x.atan(),
                    "Math.atan2" => x.atan2(y),
                    "Math.cbrt" => x.cbrt(),
                    "Math.acosh" => x.acosh(),
                    "Math.asinh" => {
                        if x == 0.0 {
                            x
                        } else {
                            x.asinh()
                        }
                    }
                    "Math.atanh" => x.atanh(),
                    "Math.cosh" => x.cosh(),
                    "Math.sinh" => x.sinh(),
                    "Math.tanh" => x.tanh(),
                    "Math.expm1" => x.exp_m1(),
                    "Math.log1p" => x.ln_1p(),
                    "Math.hypot" => {
                        let mut s = 0.0;
                        for v in &args {
                            let n = self.to_num(v)?;
                            s += n * n;
                        }
                        s.sqrt()
                    }
                    _ => return self.unsupported(n),
                })
            }
            "Intl.getCanonicalLocales" => return self.canonical_locales(&a(0)),
            "Intl.DisplayNames" | "Intl.Locale" => {
                return self.type_error(format!("Constructor {name} requires 'new'"))
            }
            "JSON.stringify" => {
                // A number or string in an object counts as its value.
                let space = match a(2) {
                    V::Obj(o) => match &o.0.borrow().kind {
                        Kind::Prim(V::Num(_)) => V::Num(a(2).num()),
                        Kind::Prim(s @ V::Str(_)) => s.clone(),
                        _ => V::Undef,
                    },
                    v => v,
                };
                let indent = match space {
                    V::Num(n) => " ".repeat(n.clamp(0.0, 10.0) as usize),
                    V::Str(s) => s.chars().take(10).collect(),
                    _ => String::new(),
                };
                if !a(1).is_nullish() {
                    return self.unsupported("JSON.stringify with a replacer");
                }
                match self.json(&a(0), &indent, "")? {
                    Some(s) => {
                        self.string_size(s.len())?;
                        V::Str(Rc::from(s))
                    }
                    None => V::Undef,
                }
            }
            "JSON.parse" => {
                let s = self.to_str(&a(0))?;
                match serde_json::from_str::<serde_json::Value>(&s) {
                    Ok(j) => V::from_json(&j),
                    Err(e) => {
                        return Err(Ctl::Throw(
                            self.error("SyntaxError", &format!("Unexpected token in JSON: {e}")),
                        ))
                    }
                }
            }
            "Date" => V::str(&date_to_string(self.now.get())),
            "Date.now" => V::Num(self.now.get()),
            "Date.parse" => V::Num(parse_date(&self.to_str(&a(0))?)),
            "Date.UTC" => {
                let n: Vec<f64> = args.iter().map(|v| v.num()).collect();
                let g = |i: usize, d: f64| n.get(i).copied().unwrap_or(d);
                V::Num(make_time(
                    g(0, 0.0),
                    g(1, 0.0),
                    g(2, 1.0),
                    g(3, 0.0),
                    g(4, 0.0),
                    g(5, 0.0),
                    g(6, 0.0),
                ))
            }
            "Symbol" => {
                let mut c = self.symbols.borrow_mut();
                *c += 1;
                let desc = match a(0) {
                    V::Undef => String::new(),
                    d => self.to_str(&d)?.to_string(),
                };
                V::Obj(O::new(Kind::Symbol(Rc::from(format!("{desc}#{}", *c))), None))
            }
            "URL.canParse" => return self.url_can_parse(&args),
            "Symbol.for" => self.registered_symbol(&self.to_str(&a(0))?),
            "RegExp" => self.construct_native("RegExp", args, None)?,
            n if super::intrinsics::ERROR_TYPES.contains(&n) => self.construct_native(name, args, None)?,
            "Proxy.revocable" => {
                let proxy = self.construct_native("Proxy", args, None)?;
                let revoke = V::Obj(O::new(Kind::Native("Proxy.revoke", Some(proxy.clone())), None));
                let out = O::new(Kind::Plain, None);
                out.set_own("proxy", proxy);
                out.set_own("revoke", revoke);
                V::Obj(out)
            }
            "Proxy.revoke" => {
                if let V::Obj(o) = &this {
                    if let Kind::Proxy(t, h) = &mut o.0.borrow_mut().kind {
                        *t = V::Null;
                        *h = V::Null;
                    }
                }
                V::Undef
            }
            "console.log" => V::Undef,
            "ns.export" => return self.namespace_export(&this),
            "encodeURIComponent" | "encodeURI" => {
                let s = self.to_str(&a(0))?;
                let keep: &[u8] = if name == "encodeURI" {
                    b"-_.!~*'();/?:@&=+$,#"
                } else {
                    b"-_.!~*'()"
                };
                let mut out = String::new();
                for b in s.as_bytes() {
                    if b.is_ascii_alphanumeric() || keep.contains(b) {
                        out.push(*b as char);
                    } else {
                        out.push_str(&format!("%{b:02X}"));
                    }
                }
                V::Str(Rc::from(out))
            }
            "decodeURIComponent" | "decodeURI" => {
                let s = self.to_str(&a(0))?;
                let bytes = s.as_bytes();
                let mut out = Vec::with_capacity(bytes.len());
                let mut i = 0;
                while i < bytes.len() {
                    if bytes[i] == b'%' {
                        match hex_byte(bytes, i + 1) {
                            Some(b) => {
                                out.push(b);
                                i += 3;
                                continue;
                            }
                            None => return Err(Ctl::Throw(self.error("URIError", "URI malformed"))),
                        }
                    }
                    out.push(bytes[i]);
                    i += 1;
                }
                match String::from_utf8(out) {
                    Ok(t) => V::Str(Rc::from(t)),
                    Err(_) => return Err(Ctl::Throw(self.error("URIError", "URI malformed"))),
                }
            }
            "Object.prototype" | "Array.prototype" | "Math" | "JSON" | "Reflect" | "Intl" | "console" => {
                return self.type_error(format!("{name} is not a function"))
            }
            _ => return self.unsupported(format!("{name}()")),
        })
    }

    /// `JSON.stringify(value)`.
    pub fn json_text(&self, v: &V) -> R<String> {
        Ok(self.json(v, "", "")?.unwrap_or_else(|| "undefined".into()))
    }

    fn json(&self, v: &V, indent: &str, cur: &str) -> R<Option<String>> {
        let _depth = self.enter()?;
        let quote = json_quote;
        Ok(match v {
            V::Undef => None,
            V::Null => Some("null".into()),
            V::Bool(b) => Some(b.to_string()),
            V::Num(n) => Some(if n.is_finite() { num_to_str(*n) } else { "null".into() }),
            V::Str(s) => Some(quote(s)),
            V::Obj(o) => {
                let to_json = self.get_str(v, "toJSON")?;
                if to_json.type_of() == "function" {
                    let r = self.call(&to_json, v.clone(), vec![])?;
                    return self.json(&r, indent, cur);
                }
                if v.type_of() == "function" || matches!(o.0.borrow().kind, Kind::Symbol(_)) {
                    return Ok(None);
                }
                // A string, number or boolean in an object is written as its value.
                let prim = match &o.0.borrow().kind {
                    Kind::Prim(p @ (V::Str(_) | V::Num(_) | V::Bool(_))) => Some(p.clone()),
                    _ => None,
                };
                if let Some(p) = prim {
                    let p = match p {
                        V::Num(_) => V::Num(self.to_num(v)?),
                        V::Str(_) => V::Str(self.to_str(v)?),
                        b => b,
                    };
                    return self.json(&p, indent, cur);
                }
                if self.visiting.borrow().iter().any(|x| x.ptr_eq(o)) {
                    return self.type_error("Converting circular structure to JSON");
                }
                self.visiting.borrow_mut().push(o.clone());
                let out = self.json_object(v, o, indent, cur);
                self.visiting.borrow_mut().pop();
                return out;
            }
        })
    }

    fn json_object(&self, v: &V, o: &O, indent: &str, cur: &str) -> R<Option<String>> {
        let quote = json_quote;
        let mut total = 0usize;
        Ok({
            {
                let inner = format!("{cur}{indent}");
                let (open, close, sep) = if indent.is_empty() {
                    (String::new(), String::new(), ",".to_string())
                } else {
                    (format!("\n{inner}"), format!("\n{cur}"), format!(",\n{inner}"))
                };
                let items = match &o.0.borrow().kind {
                    Kind::Array(items) => Some(items.clone()),
                    _ => None,
                };
                if let Some(items) = items {
                    if items.is_empty() {
                        return Ok(Some("[]".into()));
                    }
                    let mut parts = Vec::new();
                    for i in &items {
                        let part = self.json(i, indent, &inner)?.unwrap_or_else(|| "null".into());
                        total += part.len() + sep.len();
                        self.string_size(total)?;
                        parts.push(part);
                    }
                    Some(format!("[{open}{}{close}]", parts.join(&sep)))
                } else {
                    let mut parts = Vec::new();
                    for k in self.own_keys(o)? {
                        if k.starts_with("@@") {
                            continue;
                        }
                        let val = self.get_str(v, &k)?;
                        if let Some(j) = self.json(&val, indent, &inner)? {
                            let part = format!("{}:{}{j}", quote(&k), if indent.is_empty() { "" } else { " " });
                            total += part.len() + sep.len();
                            self.string_size(total)?;
                            parts.push(part);
                        }
                    }
                    if parts.is_empty() {
                        Some("{}".into())
                    } else {
                        Some(format!("{{{open}{}{close}}}", parts.join(&sep)))
                    }
                }
            }
        })
    }

    fn this_str(&self, this: &V) -> R<Rc<str>> {
        if this.is_nullish() {
            return self.type_error("String method called on null or undefined");
        }
        self.to_str(this)
    }

    fn string_method(&self, name: &str, this: &V, args: &[V]) -> R<V> {
        let s = self.this_str(this)?;
        let a = |i: usize| args.get(i).cloned().unwrap_or(V::Undef);
        let u = || self.units_of(&s);
        let int = |v: &V, d: f64| -> R<f64> {
            if matches!(v, V::Undef) {
                return Ok(d);
            }
            let n = self.to_num(v)?;
            Ok(if n.is_nan() { 0.0 } else { n.trunc() })
        };
        let clamp = |n: f64, len: usize| -> usize {
            if n < 0.0 {
                ((len as f64) + n).max(0.0) as usize
            } else {
                n.min(len as f64) as usize
            }
        };
        Ok(match name {
            "s.toString" | "s.valueOf" => V::Str(s),
            "s.trim" => same_or(&s, s.trim_matches(js_space)),
            "s.trimStart" => same_or(&s, s.trim_start_matches(js_space)),
            "s.trimEnd" => same_or(&s, s.trim_end_matches(js_space)),
            "s.toLowerCase" | "s.toLocaleLowerCase" => {
                if s.is_ascii() {
                    if s.bytes().any(|b| b.is_ascii_uppercase()) {
                        V::Str(Rc::from(s.to_ascii_lowercase()))
                    } else {
                        V::Str(s)
                    }
                } else {
                    V::Str(Rc::from(s.to_lowercase()))
                }
            }
            "s.toUpperCase" | "s.toLocaleUpperCase" => V::Str(Rc::from(s.to_uppercase())),
            // Both strings are whole characters, so one starts (or ends) with the other in UTF-16 units exactly
            // when it does in UTF-8 bytes; only a position inside the text needs counting in units.
            "s.startsWith" => {
                let p = self.to_str(&a(0))?;
                match a(1) {
                    V::Undef => V::Bool(s.starts_with(&*p)),
                    at => {
                        let all = u();
                        let at = clamp(int(&at, 0.0)?.max(0.0), all.len());
                        V::Bool(all[at..].starts_with(&units(&p)))
                    }
                }
            }
            "s.endsWith" => {
                let p = self.to_str(&a(0))?;
                match a(1) {
                    V::Undef => V::Bool(s.ends_with(&*p)),
                    end => {
                        let all = u();
                        let end = clamp(int(&end, all.len() as f64)?.max(0.0), all.len());
                        V::Bool(all[..end].ends_with(&units(&p)))
                    }
                }
            }
            "s.includes" => {
                let p = self.to_str(&a(0))?;
                V::Bool(s.contains(&*p))
            }
            // In ASCII text a byte is a unit, so the search runs on the text itself. A long text searched from a
            // position, as a loop over it does, keeps its units instead of being checked whole on every call.
            "s.indexOf" | "s.lastIndexOf"
                if (short(&s) || args.get(1).is_none_or(|v| matches!(v, V::Undef))) && s.is_ascii() =>
            {
                let p = self.to_str(&a(0))?;
                let found = if name == "s.indexOf" {
                    let from = clamp(int(&a(1), 0.0)?.max(0.0), s.len());
                    s[from..].find(&*p).map(|i| i + from)
                } else {
                    let n = match a(1) {
                        V::Undef => f64::NAN,
                        v => self.to_num(&v)?,
                    };
                    let from = if n.is_nan() {
                        s.len()
                    } else {
                        clamp(n.trunc().max(0.0), s.len())
                    };
                    s[..from.saturating_add(p.len()).min(s.len())].rfind(&*p)
                };
                V::Num(found.map(|i| i as f64).unwrap_or(-1.0))
            }
            "s.indexOf" | "s.lastIndexOf" => {
                let p = units(&self.to_str(&a(0))?);
                let all = u();
                let found = if name == "s.indexOf" {
                    let from = clamp(int(&a(1), 0.0)?.max(0.0), all.len());
                    (from..=all.len().saturating_sub(p.len()))
                        .find(|&i| all.len() >= p.len() && all[i..].starts_with(&p))
                } else {
                    // The search starts at `position` (all of the text when it is missing or not a number).
                    let n = match a(1) {
                        V::Undef => f64::NAN,
                        v => self.to_num(&v)?,
                    };
                    let from = if n.is_nan() {
                        all.len()
                    } else {
                        clamp(n.trunc().max(0.0), all.len())
                    };
                    (0..=from.min(all.len().saturating_sub(p.len())))
                        .rev()
                        .find(|&i| all.len() >= p.len() && all[i..].starts_with(&p))
                };
                V::Num(found.map(|i| i as f64).unwrap_or(-1.0))
            }
            "s.slice" if short(&s) && s.is_ascii() => {
                let start = clamp(int(&a(0), 0.0)?, s.len());
                let end = clamp(int(&a(1), s.len() as f64)?, s.len());
                ascii_part(&s, start, end)
            }
            "s.slice" => {
                let all = u();
                let start = clamp(int(&a(0), 0.0)?, all.len());
                let end = clamp(int(&a(1), all.len() as f64)?, all.len());
                if start >= end {
                    V::str("")
                } else {
                    from_units(&all[start..end])
                }
            }
            "s.substring" if short(&s) && s.is_ascii() => {
                let st = int(&a(0), 0.0)?.max(0.0).min(s.len() as f64) as usize;
                let en = int(&a(1), s.len() as f64)?.max(0.0).min(s.len() as f64) as usize;
                ascii_part(&s, st.min(en), st.max(en))
            }
            "s.substring" => {
                let all = u();
                let st = int(&a(0), 0.0)?.max(0.0).min(all.len() as f64) as usize;
                let en = int(&a(1), all.len() as f64)?.max(0.0).min(all.len() as f64) as usize;
                let (x, y) = if st <= en { (st, en) } else { (en, st) };
                from_units(&all[x..y])
            }
            "s.substr" => {
                let all = u();
                let start = clamp(int(&a(0), 0.0)?, all.len());
                let len = int(&a(1), all.len() as f64)?.max(0.0) as usize;
                from_units(&all[start..start.saturating_add(len).min(all.len())])
            }
            "s.charAt" | "s.at" | "s.charCodeAt" if short(&s) && s.is_ascii() => {
                let mut i = int(&a(0), 0.0)?;
                if name == "s.at" && i < 0.0 {
                    i += s.len() as f64;
                }
                let at = Some(i as usize).filter(|&at| i >= 0.0 && at < s.len());
                match (name, at) {
                    ("s.charCodeAt", Some(at)) => V::Num(f64::from(s.as_bytes()[at])),
                    ("s.charCodeAt", None) => V::Num(f64::NAN),
                    (_, Some(at)) => V::str(&s[at..at + 1]),
                    ("s.at", None) => V::Undef,
                    (_, None) => V::str(""),
                }
            }
            "s.charAt" | "s.at" => {
                let all = u();
                let mut i = int(&a(0), 0.0)?;
                if name == "s.at" && i < 0.0 {
                    i += all.len() as f64;
                }
                match all.get(i as usize).filter(|_| i >= 0.0) {
                    Some(c) => from_units(&[*c]),
                    None => {
                        if name == "s.at" {
                            V::Undef
                        } else {
                            V::str("")
                        }
                    }
                }
            }
            "s.charCodeAt" => {
                let all = u();
                let i = int(&a(0), 0.0)?;
                V::Num(
                    all.get(i as usize)
                        .filter(|_| i >= 0.0)
                        .map(|c| *c as f64)
                        .unwrap_or(f64::NAN),
                )
            }
            "s.codePointAt" => {
                let all = u();
                let i = int(&a(0), 0.0)? as usize;
                match char::decode_utf16(all[i.min(all.len())..].iter().copied()).next() {
                    Some(Ok(c)) => V::Num(c as u32 as f64),
                    Some(Err(e)) => V::Num(e.unpaired_surrogate() as f64),
                    None => V::Undef,
                }
            }
            "s.padStart" | "s.padEnd" => {
                let target = int(&a(0), 0.0)?.max(0.0) as usize;
                let fill: Vec<u16> = match a(1) {
                    V::Undef => vec![b' ' as u16],
                    f => units(&self.to_str(&f)?),
                };
                let all = u();
                if target <= all.len() || fill.is_empty() {
                    return Ok(V::Str(s));
                }
                if target > MAX_STRING {
                    return Err(Ctl::Throw(self.error("RangeError", "Invalid string length")));
                }
                let need = target - all.len();
                self.string_size(target.saturating_mul(3))?;
                self.charge(target.saturating_mul(2))?;
                let pad: Vec<u16> = fill.iter().copied().cycle().take(need).collect();
                let out: Vec<u16> = if name == "s.padStart" {
                    pad.into_iter().chain(all.iter().copied()).collect()
                } else {
                    all.iter().copied().chain(pad).collect()
                };
                from_units(&out)
            }
            "s.repeat" => {
                let n = int(&a(0), 0.0)?;
                if n < 0.0 || n.is_infinite() {
                    return Err(Ctl::Throw(self.error("RangeError", "Invalid count value")));
                }
                if n * s.encode_utf16().count() as f64 > MAX_STRING as f64 {
                    return Err(Ctl::Throw(self.error("RangeError", "Invalid string length")));
                }
                self.string_size(s.len().saturating_mul(n as usize))?;
                self.charge(s.len().saturating_mul(n as usize))?;
                V::Str(Rc::from(s.repeat(n as usize)))
            }
            "s.concat" => {
                let mut out = s.to_string();
                for v in args {
                    out.push_str(&self.to_str(v)?);
                }
                V::Str(Rc::from(out))
            }
            "s.localeCompare" => {
                let other = self.to_str(&a(0))?;
                V::Num(
                    match s.to_lowercase().cmp(&other.to_lowercase()).then(utf16_cmp(&s, &other)) {
                        std::cmp::Ordering::Less => -1.0,
                        std::cmp::Ordering::Equal => 0.0,
                        std::cmp::Ordering::Greater => 1.0,
                    },
                )
            }
            "s.normalize" => V::Str(s),
            "s.split" => {
                let limit = match a(1) {
                    V::Undef => usize::MAX,
                    l => self.to_num(&l)? as u32 as usize,
                };
                let sep = a(0);
                let mut parts: Vec<V> = match &sep {
                    V::Undef => vec![V::Str(s.clone())],
                    V::Obj(o) if matches!(o.0.borrow().kind, Kind::Regex(..)) => {
                        let re = regex_of(o);
                        let mut out = Vec::new();
                        let mut last = 0;
                        if s.is_empty() {
                            if re.is_match("") {
                                vec![]
                            } else {
                                vec![V::str("")]
                            }
                        } else {
                            for c in re.captures_iter(&s) {
                                let m = c.get(0).unwrap();
                                if m.start() == m.end() && (m.start() == last || m.start() == s.len()) {
                                    continue;
                                }
                                if m.end() == 0 {
                                    continue;
                                }
                                out.push(V::str(&s[last..m.start()]));
                                for g in c.iter().skip(1) {
                                    out.push(g.map(|g| V::str(g.as_str())).unwrap_or(V::Undef));
                                }
                                last = m.end();
                            }
                            out.push(V::str(&s[last..]));
                            out
                        }
                    }
                    other => {
                        let sep = self.to_str(other)?;
                        if sep.is_empty() {
                            u().iter().map(|c| from_units(&[*c])).collect()
                        } else {
                            s.split(&*sep).map(V::str).collect()
                        }
                    }
                };
                parts.truncate(limit);
                self.array(parts)
            }
            "s.replace" | "s.replaceAll" => {
                let pat = a(0);
                let rep = a(1);
                if let V::Obj(o) = &pat {
                    if matches!(o.0.borrow().kind, Kind::Regex(..)) {
                        let re = regex_of(o);
                        let global = regex_flags(o).contains('g');
                        if name == "s.replaceAll" && !global {
                            return self.type_error("replaceAll must be called with a global RegExp");
                        }
                        // A template is read once, not once per match; one without `$` is copied as it is.
                        let template = if rep.type_of() == "function" {
                            None
                        } else {
                            Some(self.to_str(&rep)?)
                        };
                        // A template without `$` uses no groups, so only where each match is is searched for.
                        if let Some(t) = template.as_ref().filter(|t| !t.contains('$')) {
                            let found = if global {
                                re.find_iter(&s)
                            } else {
                                re.find(&s).into_iter().collect()
                            };
                            if found.is_empty() {
                                return Ok(V::Str(s));
                            }
                            let mut out = String::with_capacity(s.len());
                            let mut last = 0;
                            for m in found {
                                out.push_str(&s[last..m.start()]);
                                out.push_str(t);
                                last = m.end();
                            }
                            out.push_str(&s[last..]);
                            return Ok(V::Str(Rc::from(out)));
                        }
                        let matches = if global {
                            re.captures_iter(&s)
                        } else {
                            re.captures(&s).into_iter().collect()
                        };
                        if matches.is_empty() {
                            return Ok(V::Str(s));
                        }
                        let mut out = String::with_capacity(s.len());
                        let mut last = 0;
                        // Where the match starts in UTF-16 units, counted on from the last match rather than
                        // from the start of the text each time.
                        let mut units = 0;
                        for c in &matches {
                            let m = c.get(0).unwrap();
                            out.push_str(&s[last..m.start()]);
                            units += utf16_index(&s[last..], m.start() - last);
                            match &template {
                                None => out.push_str(&self.called_replacement(&rep, c, &s, units)?),
                                Some(t) => expand_template(&mut out, t, c, &s),
                            }
                            units += utf16_index(&s[m.start()..], m.end() - m.start());
                            last = m.end();
                        }
                        out.push_str(&s[last..]);
                        return Ok(V::Str(Rc::from(out)));
                    }
                }
                let needle = self.to_str(&pat)?;
                if !needle.is_empty() && !s.contains(&*needle) {
                    return Ok(V::Str(s));
                }
                let mut out = String::new();
                let mut rest: &str = &s;
                let mut offset = 0;
                while let Some(at) = rest.find(&*needle) {
                    out.push_str(&rest[..at]);
                    let matched = &rest[at..at + needle.len()];
                    if rep.type_of() == "function" {
                        let r = self.call(
                            &rep,
                            V::Undef,
                            vec![
                                V::str(matched),
                                V::Num(utf16_index(&s, offset + at) as f64),
                                V::Str(s.clone()),
                            ],
                        )?;
                        out.push_str(&self.to_str(&r)?);
                    } else {
                        let r = self.to_str(&rep)?;
                        out.push_str(&expand_simple(
                            &r,
                            matched,
                            &s[..offset + at],
                            &s[offset + at + needle.len()..],
                        ));
                    }
                    let step = at + needle.len().max(if needle.is_empty() { 1 } else { 0 });
                    if needle.is_empty() {
                        if at < rest.len() {
                            let ch = rest[at..].chars().next().unwrap();
                            out.push(ch);
                            offset += at + ch.len_utf8();
                            rest = &rest[at + ch.len_utf8()..];
                        } else {
                            rest = "";
                        }
                    } else {
                        offset += step;
                        rest = &rest[step..];
                    }
                    if name == "s.replace" {
                        break;
                    }
                }
                out.push_str(rest);
                V::Str(Rc::from(out))
            }
            "s.match" | "s.matchAll" | "s.search" => {
                let pat = match a(0) {
                    V::Obj(o) if matches!(o.0.borrow().kind, Kind::Regex(..)) => V::Obj(o),
                    V::Undef => self.regex("(?:)", "")?,
                    other => self.regex(
                        &regex_escape_src(&self.to_str(&other)?),
                        if name == "s.matchAll" { "g" } else { "" },
                    )?,
                };
                let o = pat.obj().unwrap().clone();
                let re = regex_of(&o);
                let global = regex_flags(&o).contains('g');
                match name {
                    "s.search" => V::Num(re.find(&s).map(|m| utf16_index(&s, m.start()) as f64).unwrap_or(-1.0)),
                    "s.match" if global => {
                        let all: Vec<V> = re.find_iter(&s).into_iter().map(|m| V::str(m.as_str())).collect();
                        if all.is_empty() {
                            V::Null
                        } else {
                            self.array(all)
                        }
                    }
                    "s.match" => match re.captures(&s) {
                        Some(c) => self.match_array(&re, &c, &s),
                        None => V::Null,
                    },
                    _ => {
                        let all: Vec<V> = re
                            .captures_iter(&s)
                            .into_iter()
                            .map(|c| self.match_array(&re, &c, &s))
                            .collect();
                        self.array(all)
                    }
                }
            }
            _ => return self.unsupported(format!("String.prototype.{}", &name[2..])),
        })
    }

    pub fn match_array(&self, re: &Re, c: &Caps, s: &str) -> V {
        let items: Vec<V> = c
            .iter()
            .map(|g| g.map(|g| V::str(g.as_str())).unwrap_or(V::Undef))
            .collect();
        let arr = O::new(Kind::Array(items), None);
        arr.set_own("index", V::Num(utf16_index(s, c.get(0).unwrap().start()) as f64));
        arr.set_own("input", V::str(s));
        let names: Vec<&str> = re.capture_names().collect();
        if names.is_empty() {
            arr.set_own("groups", V::Undef);
        } else {
            let g = O::new(Kind::Plain, None);
            g.0.borrow_mut().bare = true;
            for n in names {
                g.set_own(n, c.name(n).map(|m| V::str(m.as_str())).unwrap_or(V::Undef));
            }
            arr.set_own("groups", V::Obj(g));
        }
        V::Obj(arr)
    }

    /// What a replacer function returns for one match: called with the match, its groups, where it starts and
    /// the whole text, which is passed as the same string rather than copied for every match.
    fn called_replacement(&self, rep: &V, c: &Caps, s: &Rc<str>, at: usize) -> R<Rc<str>> {
        let mut args: Vec<V> = c
            .iter()
            .map(|g| g.map(|g| V::str(g.as_str())).unwrap_or(V::Undef))
            .collect();
        args.push(V::Num(at as f64));
        args.push(V::Str(s.clone()));
        let r = self.call(rep, V::Undef, args)?;
        self.to_str(&r)
    }

    fn number_method(&self, name: &str, this: &V, args: &[V]) -> R<V> {
        let x = match this {
            V::Num(x) => *x,
            V::Obj(o) if matches!(o.0.borrow().kind, Kind::Prim(V::Num(_))) => this.num(),
            _ => {
                return self.type_error(format!(
                    "Number.prototype.{} requires that 'this' be a Number",
                    &name[2..]
                ))
            }
        };
        let a = |i: usize| args.get(i).cloned().unwrap_or(V::Undef);
        Ok(match name {
            "n.valueOf" => V::Num(x),
            "n.toFixed" => {
                let d = match a(0) {
                    V::Undef => 0.0,
                    v => self.to_num(&v)?.trunc(),
                };
                if !(0.0..=100.0).contains(&d) {
                    return Err(Ctl::Throw(
                        self.error("RangeError", "toFixed() digits argument must be between 0 and 100"),
                    ));
                }
                V::Str(Rc::from(to_fixed(x, d as usize)))
            }
            "n.toString" => match a(0) {
                V::Undef => V::Str(Rc::from(num_to_str(x))),
                r => {
                    let radix = self.to_num(&r)? as u32;
                    if radix == 10 {
                        V::Str(Rc::from(num_to_str(x)))
                    } else if x.fract() == 0.0 && x.is_finite() && (2..=36).contains(&radix) {
                        let mut n = x.abs() as u64;
                        let mut digits = Vec::new();
                        loop {
                            digits.push(std::char::from_digit((n % radix as u64) as u32, radix).unwrap());
                            n /= radix as u64;
                            if n == 0 {
                                break;
                            }
                        }
                        let s: String = digits.iter().rev().collect();
                        V::Str(Rc::from(if x < 0.0 { format!("-{s}") } else { s }))
                    } else {
                        return self.unsupported("Number.prototype.toString with a fractional value and radix");
                    }
                }
            },
            "n.toPrecision" => match a(0) {
                V::Undef => V::Str(Rc::from(num_to_str(x))),
                p => {
                    let p = self.to_num(&p)? as usize;
                    if x == 0.0 || !x.is_finite() {
                        return Ok(V::Str(Rc::from(if x == 0.0 {
                            to_fixed(0.0, p.saturating_sub(1))
                        } else {
                            num_to_str(x)
                        })));
                    }
                    let e = x.abs().log10().floor() as i32;
                    if e < -6 || e >= p as i32 {
                        return self.unsupported("toPrecision in exponent form");
                    }
                    V::Str(Rc::from(to_fixed(x, (p as i32 - 1 - e).max(0) as usize)))
                }
            },
            "n.toLocaleString" => {
                let locale = match a(0) {
                    V::Undef => "en-US".to_string(),
                    l => self.to_str(&l)?.to_string(),
                };
                // Separators, and the fewest integer digits that are grouped: Bulgarian leaves 1234 whole.
                let (group_sep, dec_sep, min_grouped) = match locale.split('-').next().unwrap_or("") {
                    "en" => (",", ".", 4),
                    "bg" => ("\u{a0}", ",", 5),
                    _ => return self.unsupported(format!("number formatting for locale {locale}")),
                };
                let (mut min_frac, mut max_frac) = (0usize, 3usize);
                let options = a(1);
                if let V::Obj(o) = &options {
                    for key in self.own_keys(o)? {
                        let digits = |v: f64| (0.0..=100.0).contains(&v) && v.fract() == 0.0;
                        let value = self.get_str(&options, &key)?;
                        if matches!(value, V::Undef) {
                            continue;
                        }
                        let v = self.to_num(&value)?;
                        match &*key {
                            "minimumFractionDigits" if digits(v) => min_frac = v as usize,
                            "maximumFractionDigits" if digits(v) => max_frac = v as usize,
                            _ => {
                                return self
                                    .unsupported(format!("Number.prototype.toLocaleString with the option {key}"));
                            }
                        }
                    }
                    let has = |k: &str| self.get_str(&options, k).map(|v| !matches!(v, V::Undef));
                    if has("minimumFractionDigits")? && !has("maximumFractionDigits")? {
                        max_frac = max_frac.max(min_frac);
                    } else if !has("minimumFractionDigits")? {
                        min_frac = min_frac.min(max_frac);
                    }
                    if min_frac > max_frac {
                        return Err(Ctl::Throw(
                            self.error("RangeError", "maximumFractionDigits value is out of range."),
                        ));
                    }
                } else if !options.is_nullish() {
                    return self.unsupported("Number.prototype.toLocaleString with options that are not an object");
                }
                if x.is_nan() {
                    return Ok(V::str("NaN"));
                }
                if x.is_infinite() {
                    return Ok(V::str(if x < 0.0 { "-∞" } else { "∞" }));
                }
                if x.abs() >= 1e21 {
                    return self.unsupported("Number.prototype.toLocaleString of a number of 21 digits or more");
                }
                let fixed = to_fixed(x, max_frac);
                let (int, frac) = fixed.split_once('.').unwrap_or((&fixed, ""));
                let mut frac = frac.trim_end_matches('0').to_string();
                while frac.len() < min_frac {
                    frac.push('0');
                }
                let neg = x.is_sign_negative();
                let digits = int.trim_start_matches('-');
                let grouped = if digits.len() >= min_grouped {
                    group(digits, group_sep)
                } else {
                    digits.to_string()
                };
                let mut s = format!("{}{}", if neg { "-" } else { "" }, grouped);
                if !frac.is_empty() {
                    s.push_str(dec_sep);
                    s.push_str(&frac);
                }
                V::Str(Rc::from(s))
            }
            _ => return self.unsupported(format!("Number.prototype.{}", &name[2..])),
        })
    }

    fn array_items(&self, this: &V) -> R<(O, Vec<V>)> {
        match this {
            V::Obj(o) => {
                if let Kind::Array(items) = &o.0.borrow().kind {
                    return Ok((o.clone(), items.clone()));
                }
                // Array methods borrowed for an array-like (`arguments`, a NodeList).
                let len = self.to_num(&self.get_str(this, "length")?)?;
                let len = if len.is_nan() { 0 } else { len as usize };
                let mut v = Vec::with_capacity(len);
                for i in 0..len {
                    v.push(self.get_str(this, &i.to_string())?);
                }
                Ok((o.clone(), v))
            }
            V::Str(s) => Ok((
                O::new(Kind::Plain, None),
                s.chars().map(|c| V::str(&c.to_string())).collect(),
            )),
            _ => self.type_error("Array method called on a value that is not an array"),
        }
    }

    fn with_items<T>(&self, o: &O, f: impl FnOnce(&mut Vec<V>) -> T) -> R<T> {
        let mut d = o.0.borrow_mut();
        match &mut d.kind {
            Kind::Array(items) => Ok(f(items)),
            _ => self.unsupported("mutating an array-like object"),
        }
    }

    fn array_method(&self, name: &str, this: &V, args: &[V]) -> R<V> {
        // What only touches the ends of a real array works on it in place: copying the items first made a loop
        // of `push` take time in the square of its length.
        if let V::Obj(o) = this {
            if matches!(o.0.borrow().kind, Kind::Array(_)) {
                match name {
                    "a.push" => {
                        self.charge(args.len() * 16)?;
                        return Ok(V::Num(self.with_items(o, |v| {
                            v.extend(args.iter().cloned());
                            v.len()
                        })? as f64));
                    }
                    "a.pop" => return self.with_items(o, |v| v.pop().unwrap_or(V::Undef)),
                    "a.shift" => return self.with_items(o, |v| if v.is_empty() { V::Undef } else { v.remove(0) }),
                    "a.unshift" => {
                        self.charge(args.len() * 16)?;
                        return Ok(V::Num(self.with_items(o, |v| {
                            for (i, x) in args.iter().enumerate() {
                                v.insert(i, x.clone());
                            }
                            v.len()
                        })? as f64));
                    }
                    _ => {}
                }
            }
        }
        let (o, items) = self.array_items(this)?;
        let a = |i: usize| args.get(i).cloned().unwrap_or(V::Undef);
        let cb = a(0);
        let cb_this = a(1);
        let each = |i: usize, item: &V| -> R<V> {
            self.call(&cb, cb_this.clone(), vec![item.clone(), V::Num(i as f64), this.clone()])
        };
        let rel = |v: &V, len: usize, d: f64| -> R<usize> {
            let n = if matches!(v, V::Undef) {
                d
            } else {
                let n = self.to_num(v)?;
                if n.is_nan() {
                    0.0
                } else {
                    n.trunc()
                }
            };
            Ok(if n < 0.0 {
                ((len as f64) + n).max(0.0) as usize
            } else {
                n.min(len as f64) as usize
            })
        };
        Ok(match name {
            "a.map" => {
                let mut out = Vec::with_capacity(items.len());
                for (i, item) in items.iter().enumerate() {
                    out.push(each(i, item)?);
                }
                self.array(out)
            }
            "a.filter" => {
                let mut out = Vec::new();
                for (i, item) in items.iter().enumerate() {
                    if each(i, item)?.truthy() {
                        out.push(item.clone());
                    }
                }
                self.array(out)
            }
            "a.forEach" => {
                for (i, item) in items.iter().enumerate() {
                    each(i, item)?;
                }
                V::Undef
            }
            "a.find" | "a.findIndex" => {
                for (i, item) in items.iter().enumerate() {
                    if each(i, item)?.truthy() {
                        return Ok(if name == "a.find" {
                            item.clone()
                        } else {
                            V::Num(i as f64)
                        });
                    }
                }
                if name == "a.find" {
                    V::Undef
                } else {
                    V::Num(-1.0)
                }
            }
            "a.findLast" | "a.findLastIndex" => {
                for (i, item) in items.iter().enumerate().rev() {
                    if each(i, item)?.truthy() {
                        return Ok(if name == "a.findLast" {
                            item.clone()
                        } else {
                            V::Num(i as f64)
                        });
                    }
                }
                if name == "a.findLast" {
                    V::Undef
                } else {
                    V::Num(-1.0)
                }
            }
            "a.some" => {
                for (i, item) in items.iter().enumerate() {
                    if each(i, item)?.truthy() {
                        return Ok(V::Bool(true));
                    }
                }
                V::Bool(false)
            }
            "a.every" => {
                for (i, item) in items.iter().enumerate() {
                    if !each(i, item)?.truthy() {
                        return Ok(V::Bool(false));
                    }
                }
                V::Bool(true)
            }
            "a.reduce" | "a.reduceRight" => {
                let order: Vec<usize> = if name == "a.reduce" {
                    (0..items.len()).collect()
                } else {
                    (0..items.len()).rev().collect()
                };
                let mut it = order.into_iter();
                let mut acc = if args.len() >= 2 {
                    a(1)
                } else {
                    match it.next() {
                        Some(i) => items[i].clone(),
                        None => return self.type_error("Reduce of empty array with no initial value"),
                    }
                };
                for i in it {
                    acc = self.call(
                        &cb,
                        V::Undef,
                        vec![acc, items[i].clone(), V::Num(i as f64), this.clone()],
                    )?;
                }
                acc
            }
            "a.flatMap" => {
                let mut out = Vec::new();
                for (i, item) in items.iter().enumerate() {
                    let r = each(i, item)?;
                    match &r {
                        V::Obj(x) if x.is_array() => out.extend(self.iterate(&r)?),
                        _ => out.push(r),
                    }
                }
                self.array(out)
            }
            "a.flat" => {
                let depth = match a(0) {
                    V::Undef => 1.0,
                    d => self.to_num(&d)?,
                };
                fn flat(i: &Interp, items: &[V], depth: f64, out: &mut Vec<V>) -> R<()> {
                    for item in items {
                        match item {
                            V::Obj(x) if x.is_array() && depth >= 1.0 => {
                                let inner = i.iterate(item)?;
                                flat(i, &inner, depth - 1.0, out)?;
                            }
                            _ => out.push(item.clone()),
                        }
                    }
                    Ok(())
                }
                let mut out = Vec::new();
                flat(self, &items, depth, &mut out)?;
                self.array(out)
            }
            "a.includes" => V::Bool(Interp::includes(&items, &a(0))),
            "a.indexOf" => V::Num(
                items
                    .iter()
                    .position(|x| strict_eq(x, &a(0)))
                    .map(|i| i as f64)
                    .unwrap_or(-1.0),
            ),
            "a.lastIndexOf" => V::Num(
                items
                    .iter()
                    .rposition(|x| strict_eq(x, &a(0)))
                    .map(|i| i as f64)
                    .unwrap_or(-1.0),
            ),
            "a.join" | "a.toString" => {
                let sep = match a(0) {
                    V::Undef => Rc::from(","),
                    s if name == "a.join" => self.to_str(&s)?,
                    _ => Rc::from(","),
                };
                let _depth = self.enter()?;
                let mut parts = Vec::with_capacity(items.len());
                let mut total = 0usize;
                for i in &items {
                    let part: Rc<str> = if i.is_nullish() { Rc::from("") } else { self.to_str(i)? };
                    total = total.saturating_add(part.len() + sep.len());
                    self.string_size(total)?;
                    parts.push(part);
                }
                let joined = parts.join(&sep);
                V::Str(Rc::from(joined))
            }
            "a.slice" => {
                let start = rel(&a(0), items.len(), 0.0)?;
                let end = rel(&a(1), items.len(), items.len() as f64)?;
                self.array(if start < end {
                    items[start..end].to_vec()
                } else {
                    vec![]
                })
            }
            "a.at" => {
                let n = self.to_num(&a(0))?.trunc();
                let i = if n < 0.0 { items.len() as f64 + n } else { n };
                if i < 0.0 {
                    V::Undef
                } else {
                    items.get(i as usize).cloned().unwrap_or(V::Undef)
                }
            }
            "a.concat" => {
                let mut out = items.clone();
                for v in args {
                    match v {
                        V::Obj(x) if x.is_array() => out.extend(self.iterate(v)?),
                        _ => out.push(v.clone()),
                    }
                }
                self.array(out)
            }
            "a.keys" => self.array((0..items.len()).map(|i| V::Num(i as f64)).collect()),
            "a.values" => self.array(items),
            "a.entries" => {
                let out = items
                    .iter()
                    .enumerate()
                    .map(|(i, v)| self.array(vec![V::Num(i as f64), v.clone()]))
                    .collect();
                self.array(out)
            }
            "a.push" => V::Num({
                self.charge(args.len() * 16)?;
                self.with_items(&o, |v| {
                    v.extend(args.iter().cloned());
                    v.len()
                })? as f64
            }),
            "a.unshift" => V::Num(self.with_items(&o, |v| {
                for (i, x) in args.iter().enumerate() {
                    v.insert(i, x.clone());
                }
                v.len()
            })? as f64),
            "a.pop" => self.with_items(&o, |v| v.pop().unwrap_or(V::Undef))?,
            "a.shift" => self.with_items(&o, |v| if v.is_empty() { V::Undef } else { v.remove(0) })?,
            "a.reverse" => {
                self.with_items(&o, |v| v.reverse())?;
                this.clone()
            }
            "a.toReversed" => {
                let mut v = items.clone();
                v.reverse();
                self.array(v)
            }
            "a.fill" => {
                let len = items.len();
                let start = rel(&a(1), len, 0.0)?;
                let end = rel(&a(2), len, len as f64)?;
                let value = a(0);
                self.with_items(&o, |v| {
                    for x in v.iter_mut().take(end).skip(start) {
                        *x = value.clone();
                    }
                })?;
                this.clone()
            }
            "a.splice" => {
                let len = items.len();
                let start = rel(&a(0), len, 0.0)?;
                let count = match args.len() {
                    0 => 0,
                    1 => len - start,
                    _ => (self.to_num(&a(1))?.max(0.0) as usize).min(len - start),
                };
                let insert: Vec<V> = args.iter().skip(2).cloned().collect();
                let removed = self.with_items(&o, |v| v.splice(start..start + count, insert).collect::<Vec<_>>())?;
                self.array(removed)
            }
            "a.sort" | "a.toSorted" => {
                let mut sorted = items.clone();
                let failure: RefCell<Option<Ctl>> = RefCell::new(None);
                let cmp = a(0);
                sorted.sort_by(|x, y| {
                    if failure.borrow().is_some() {
                        return std::cmp::Ordering::Equal;
                    }
                    match (x, y) {
                        (V::Undef, V::Undef) => return std::cmp::Ordering::Equal,
                        (V::Undef, _) => return std::cmp::Ordering::Greater,
                        (_, V::Undef) => return std::cmp::Ordering::Less,
                        _ => {}
                    }
                    let r = if cmp.is_nullish() {
                        match (self.to_str(x), self.to_str(y)) {
                            (Ok(a), Ok(b)) => Ok(utf16_cmp(&a, &b)),
                            (Err(e), _) | (_, Err(e)) => Err(e),
                        }
                    } else {
                        self.call(&cmp, V::Undef, vec![x.clone(), y.clone()])
                            .and_then(|r| self.to_num(&r))
                            .map(|n| {
                                if n < 0.0 {
                                    std::cmp::Ordering::Less
                                } else if n > 0.0 {
                                    std::cmp::Ordering::Greater
                                } else {
                                    std::cmp::Ordering::Equal
                                }
                            })
                    };
                    r.unwrap_or_else(|e| {
                        *failure.borrow_mut() = Some(e);
                        std::cmp::Ordering::Equal
                    })
                });
                if let Some(e) = failure.into_inner() {
                    return Err(e);
                }
                if name == "a.toSorted" {
                    self.array(sorted)
                } else {
                    self.with_items(&o, |v| *v = sorted)?;
                    this.clone()
                }
            }
            "a.with" => {
                let mut v = items.clone();
                let i = rel(&a(0), v.len(), 0.0)?;
                if i < v.len() {
                    v[i] = a(1);
                }
                self.array(v)
            }
            _ => return self.unsupported(format!("Array.prototype.{}", &name[2..])),
        })
    }

    fn collection_method(&self, name: &str, this: &V, args: &[V]) -> R<V> {
        let Some(o) = this.obj().cloned() else {
            return self.type_error("not a collection");
        };
        let a = |i: usize| args.get(i).cloned().unwrap_or(V::Undef);
        let is_map = matches!(o.0.borrow().kind, Kind::Map(_));
        let is_set = matches!(o.0.borrow().kind, Kind::Set(_));
        if (name.starts_with("map.") && !is_map) || (name.starts_with("set.") && !is_set) {
            return self.type_error(format!(
                "Method {}.prototype.{} called on incompatible receiver {}",
                if is_map || name.starts_with("map.") {
                    "Map"
                } else {
                    "Set"
                },
                name.split_once('.').map_or(name, |(_, m)| m),
                self.describe(this)
            ));
        }
        Ok(match name {
            "map.get" => match &o.0.borrow().kind {
                Kind::Map(m) => m
                    .iter()
                    .find(|(k, _)| same_value_zero(k, &a(0)))
                    .map(|(_, v)| v.clone())
                    .unwrap_or(V::Undef),
                _ => V::Undef,
            },
            "map.set" => {
                if let Kind::Map(m) = &mut o.0.borrow_mut().kind {
                    if let Some(slot) = m.iter_mut().find(|(k, _)| same_value_zero(k, &a(0))) {
                        slot.1 = a(1);
                    } else {
                        m.push((a(0), a(1)));
                    }
                }
                this.clone()
            }
            "set.add" => {
                if let Kind::Set(s) = &mut o.0.borrow_mut().kind {
                    if !Interp::includes(s, &a(0)) {
                        s.push(a(0));
                    }
                }
                this.clone()
            }
            "map.has" | "set.has" => V::Bool(match &o.0.borrow().kind {
                Kind::Map(m) => m.iter().any(|(k, _)| same_value_zero(k, &a(0))),
                Kind::Set(s) => Interp::includes(s, &a(0)),
                _ => false,
            }),
            "map.delete" | "set.delete" => V::Bool(match &mut o.0.borrow_mut().kind {
                Kind::Map(m) => {
                    let before = m.len();
                    m.retain(|(k, _)| !same_value_zero(k, &a(0)));
                    before != m.len()
                }
                Kind::Set(s) => {
                    let before = s.len();
                    s.retain(|k| !same_value_zero(k, &a(0)));
                    before != s.len()
                }
                _ => false,
            }),
            "map.size" | "set.size" => match &o.0.borrow().kind {
                Kind::Map(m) if name == "map.size" => V::Num(m.len() as f64),
                Kind::Set(items) if name == "set.size" => V::Num(items.len() as f64),
                _ => {
                    return self.type_error(format!(
                        "get {}.size called on an incompatible receiver",
                        if name == "map.size" {
                            "Map.prototype"
                        } else {
                            "Set.prototype"
                        }
                    ))
                }
            },
            "map.clear" | "set.clear" => {
                match &mut o.0.borrow_mut().kind {
                    Kind::Map(m) => m.clear(),
                    Kind::Set(s) => s.clear(),
                    _ => {}
                }
                V::Undef
            }
            "map.keys" | "map.values" | "map.entries" | "set.keys" | "set.values" | "set.entries" => {
                let pairs: Vec<(V, V)> = match &o.0.borrow().kind {
                    Kind::Map(m) => m.clone(),
                    Kind::Set(s) => s.iter().map(|v| (v.clone(), v.clone())).collect(),
                    _ => vec![],
                };
                let out = pairs
                    .into_iter()
                    .map(|(k, v)| match name.split('.').nth(1).unwrap() {
                        "keys" => k,
                        "values" => v,
                        _ => self.array(vec![k, v]),
                    })
                    .collect();
                self.array(out)
            }
            "map.forEach" | "set.forEach" => {
                let pairs: Vec<(V, V)> = match &o.0.borrow().kind {
                    Kind::Map(m) => m.clone(),
                    Kind::Set(s) => s.iter().map(|v| (v.clone(), v.clone())).collect(),
                    _ => vec![],
                };
                for (k, v) in pairs {
                    self.call(&a(0), a(1), vec![v, k, this.clone()])?;
                }
                let _ = is_map;
                V::Undef
            }
            _ => return self.unsupported(name),
        })
    }

    fn regex_method(&self, name: &str, this: &V, args: &[V]) -> R<V> {
        let Some(o) = this
            .obj()
            .filter(|o| matches!(o.0.borrow().kind, Kind::Regex(..)))
            .cloned()
        else {
            return self.type_error(format!(
                "RegExp.prototype.{} called on a value that is not a RegExp",
                &name[3..]
            ));
        };
        let s = self.to_str(&args.first().cloned().unwrap_or(V::Undef))?;
        let re = regex_of(&o);
        let flags = regex_flags(&o);
        let sticky_or_global = flags.contains('g') || flags.contains('y');
        let last = match &o.0.borrow().kind {
            Kind::Regex(_, _, _, l) => *l,
            _ => 0,
        };
        if name == "re.toString" {
            return Ok(V::Str(self.to_str(this)?));
        }
        if name == "re.test" && !sticky_or_global {
            // Neither the match nor `lastIndex` is wanted: only whether there is one.
            return Ok(V::Bool(re.is_match(&s)));
        }
        let start = if sticky_or_global { byte_index(&s, last) } else { 0 };
        if start > s.len() {
            set_last(&o, 0);
            return Ok(if name == "re.test" { V::Bool(false) } else { V::Null });
        }
        let found = re
            .captures_at(&s, start)
            .filter(|c| !flags.contains('y') || c.get(0).unwrap().start() == start);
        match found {
            Some(c) => {
                if sticky_or_global {
                    let m = c.get(0).unwrap();
                    let end = if m.start() == m.end() {
                        m.end() + s[m.end()..].chars().next().map(|c| c.len_utf8()).unwrap_or(1)
                    } else {
                        m.end()
                    };
                    set_last(&o, utf16_index(&s, end.min(s.len())) + usize::from(end > s.len()));
                }
                Ok(if name == "re.test" {
                    V::Bool(true)
                } else {
                    self.match_array(&re, &c, &s)
                })
            }
            None => {
                if sticky_or_global {
                    set_last(&o, 0);
                }
                Ok(if name == "re.test" { V::Bool(false) } else { V::Null })
            }
        }
    }

    fn date_method(&self, name: &str, this: &V, args: &[V]) -> R<V> {
        let Some(o) = this.obj().cloned() else {
            return self.type_error("not a Date");
        };
        let t = match &o.0.borrow().kind {
            Kind::Date(t) => *t,
            _ => return self.type_error("not a Date"),
        };
        let field = |i: usize| -> f64 {
            if t.is_nan() {
                return f64::NAN;
            }
            let c = civil(t);
            [c.0, c.1, c.2, c.3, c.4, c.5, c.6][i] as f64
        };
        let set = |nt: f64| -> V {
            if let Kind::Date(x) = &mut o.0.borrow_mut().kind {
                *x = nt;
            }
            V::Num(nt)
        };
        let n = |i: usize| -> R<f64> { self.to_num(&args.get(i).cloned().unwrap_or(V::Undef)) };
        Ok(match name {
            "d.getTime" | "d.valueOf" => V::Num(t),
            "d.getFullYear" | "d.getUTCFullYear" => V::Num(field(0)),
            "d.getMonth" | "d.getUTCMonth" => V::Num(field(1)),
            "d.getDate" | "d.getUTCDate" => V::Num(field(2)),
            "d.getHours" | "d.getUTCHours" => V::Num(field(3)),
            "d.getMinutes" | "d.getUTCMinutes" => V::Num(field(4)),
            "d.getSeconds" | "d.getUTCSeconds" => V::Num(field(5)),
            "d.getMilliseconds" => V::Num(field(6)),
            "d.getDay" | "d.getUTCDay" => V::Num(if t.is_nan() { f64::NAN } else { weekday(t) as f64 }),
            "d.getTimezoneOffset" => V::Num(0.0),
            "d.toISOString" | "d.toJSON" => {
                if t.is_nan() {
                    if name == "d.toJSON" {
                        return Ok(V::Null);
                    }
                    return Err(Ctl::Throw(self.error("RangeError", "Invalid time value")));
                }
                V::Str(Rc::from(iso(t)))
            }
            "d.toString" => V::Str(Rc::from(date_to_string(t))),
            "d.toLocaleDateString" | "d.toLocaleTimeString" | "d.toLocaleString" => {
                let wants = match name {
                    "d.toLocaleDateString" => super::intl::Wants::Date,
                    "d.toLocaleTimeString" => super::intl::Wants::Time,
                    _ => super::intl::Wants::Both,
                };
                let parts = (!t.is_nan()).then(|| {
                    let c = civil(t);
                    super::intl::Parts {
                        year: c.0,
                        month: c.1 as usize,
                        day: c.2,
                        hour: c.3,
                        minute: c.4,
                        second: c.5,
                        weekday: weekday(t),
                    }
                });
                let a = |i: usize| args.get(i).cloned().unwrap_or(V::Undef);
                return self.locale_date(parts, wants, &a(0), &a(1));
            }
            "d.setTime" => set(n(0)?),
            "d.setFullYear" => set(make_time(
                n(0)?,
                field(1),
                field(2),
                field(3),
                field(4),
                field(5),
                field(6),
            )),
            "d.setMonth" => set(make_time(
                field(0),
                n(0)?,
                field(2),
                field(3),
                field(4),
                field(5),
                field(6),
            )),
            "d.setDate" => set(make_time(
                field(0),
                field(1),
                n(0)?,
                field(3),
                field(4),
                field(5),
                field(6),
            )),
            "d.setHours" => set(make_time(
                field(0),
                field(1),
                field(2),
                n(0)?,
                if args.len() > 1 { n(1)? } else { field(4) },
                if args.len() > 2 { n(2)? } else { field(5) },
                if args.len() > 3 { n(3)? } else { field(6) },
            )),
            "d.setMinutes" => set(make_time(
                field(0),
                field(1),
                field(2),
                field(3),
                n(0)?,
                field(5),
                field(6),
            )),
            "d.setSeconds" => set(make_time(
                field(0),
                field(1),
                field(2),
                field(3),
                field(4),
                n(0)?,
                field(6),
            )),
            "d.setMilliseconds" => set(make_time(
                field(0),
                field(1),
                field(2),
                field(3),
                field(4),
                field(5),
                n(0)?,
            )),
            _ => return self.unsupported(format!("Date.prototype.{}", &name[2..])),
        })
    }
}

trait DateKind {
    fn kind_date(&self) -> f64;
}
impl DateKind for super::value::Data {
    fn kind_date(&self) -> f64 {
        match &self.kind {
            Kind::Date(t) => *t,
            _ => f64::NAN,
        }
    }
}

/// A string short enough to be read whole on every call: a longer one is indexed through its kept UTF-16 units,
/// so a loop over it stays linear.
fn short(s: &str) -> bool {
    s.len() < 64
}

/// `part` of `s` as a new string, or `s` itself when it is all of it.
fn same_or(s: &Rc<str>, part: &str) -> V {
    if part.len() == s.len() {
        V::Str(s.clone())
    } else {
        V::str(part)
    }
}

/// Units `start..end` of an ASCII string, which are its bytes.
fn ascii_part(s: &Rc<str>, start: usize, end: usize) -> V {
    if start >= end {
        V::str("")
    } else {
        same_or(s, &s[start..end])
    }
}

fn js_space(c: char) -> bool {
    c.is_whitespace() || c == '\u{feff}'
}

pub fn regex_of(o: &O) -> Rc<Re> {
    match &o.0.borrow().kind {
        Kind::Regex(r, ..) => r.clone(),
        _ => unreachable!(),
    }
}
fn regex_flags(o: &O) -> Rc<str> {
    match &o.0.borrow().kind {
        Kind::Regex(_, _, f, _) => f.clone(),
        _ => Rc::from(""),
    }
}
fn set_last(o: &O, v: usize) {
    if let Kind::Regex(_, _, _, l) = &mut o.0.borrow_mut().kind {
        *l = v;
    }
}
fn regex_escape_src(s: &str) -> String {
    let mut out = String::new();
    for c in s.chars() {
        if "\\^$.|?*+()[]{}/".contains(c) {
            out.push('\\');
        }
        out.push(c);
    }
    out
}
/// A replacement string for a string pattern: `$&`, `` $` ``, `$'` and `$$`.
/// A replacement template for one regular-expression match: `$$`, `$&`, `` $` ``, `$'`, `$1`–`$99` and `$<name>`
/// are filled in, and everything else is copied.
fn expand_template(out: &mut String, template: &str, c: &Caps, s: &str) {
    let m = c.get(0).unwrap();
    let t = template.as_bytes();
    let mut i = 0;
    let mut plain = 0;
    while i < t.len() {
        if t[i] != b'$' || i + 1 >= t.len() {
            i += 1;
            continue;
        }
        let taken: Option<(usize, &str)> = match t[i + 1] {
            b'$' => Some((2, "$")),
            b'&' => Some((2, m.as_str())),
            b'`' => Some((2, &s[..m.start()])),
            b'\'' => Some((2, &s[m.end()..])),
            d if d.is_ascii_digit() => {
                let one = usize::from(d - b'0');
                let two = t
                    .get(i + 2)
                    .filter(|c| c.is_ascii_digit())
                    .map(|c2| one * 10 + usize::from(c2 - b'0'))
                    .filter(|g| *g > 0 && *g < c.len());
                match two {
                    Some(g) => Some((3, c.get(g).map(|x| x.as_str()).unwrap_or(""))),
                    None if one > 0 && one < c.len() => Some((2, c.get(one).map(|x| x.as_str()).unwrap_or(""))),
                    None => None,
                }
            }
            b'<' => template[i + 2..].find('>').map(|end| {
                let name = &template[i + 2..i + 2 + end];
                (3 + end, c.name(name).map(|x| x.as_str()).unwrap_or(""))
            }),
            _ => None,
        };
        match taken {
            Some((width, text)) => {
                out.push_str(&template[plain..i]);
                out.push_str(text);
                i += width;
                plain = i;
            }
            None => i += 1,
        }
    }
    out.push_str(&template[plain..]);
}

fn expand_simple(rep: &str, matched: &str, before: &str, after: &str) -> String {
    if !rep.contains('$') {
        return rep.to_string();
    }
    let mut out = String::new();
    let mut chars = rep.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '$' {
            match chars.peek() {
                Some('$') => {
                    out.push('$');
                    chars.next();
                }
                Some('&') => {
                    out.push_str(matched);
                    chars.next();
                }
                Some('`') => {
                    out.push_str(before);
                    chars.next();
                }
                Some('\'') => {
                    out.push_str(after);
                    chars.next();
                }
                _ => out.push('$'),
            }
        } else {
            out.push(c);
        }
    }
    out
}

/// A JSON string literal, as `JSON.stringify` writes one.
fn json_quote(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    if !s.bytes().any(|b| b < 0x20 || b == b'"' || b == b'\\') {
        out.push_str(s);
        out.push('"');
        return out;
    }
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{8}' => out.push_str("\\b"),
            '\u{c}' => out.push_str("\\f"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}
