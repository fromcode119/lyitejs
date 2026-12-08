//! Dates written as ICU 78 writes them in Node 22: the locale data of `intl_date_data`, ICU's
//! DateTimePatternGenerator (a skeleton such as `yMMMd` to the locale's pattern), the Gregorian, Buddhist and Persian
//! calendars, and SimpleDateFormat's writing of each pattern field.

use super::intl_date_data as data;
use super::intl_number as numbers;
use super::intl_tz::{self as tz, Tz};
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::OnceLock;

pub type Unsupported = String;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Calendar {
    Gregorian,
    Buddhist,
    Persian,
}

impl Calendar {
    pub fn name(self) -> &'static str {
        match self {
            Calendar::Gregorian => "gregory",
            Calendar::Buddhist => "buddhist",
            Calendar::Persian => "persian",
        }
    }
}

// ---- locale data ------------------------------------------------------------------------------------------------

fn records() -> &'static HashMap<&'static str, Vec<&'static str>> {
    static MAP: OnceLock<HashMap<&'static str, Vec<&'static str>>> = OnceLock::new();
    MAP.get_or_init(|| {
        data::LOCALES
            .lines()
            .filter_map(|line| {
                let mut fields = line.split('\t');
                Some((fields.next()?, fields.collect()))
            })
            .collect()
    })
}

/// The calendar a locale uses when none is asked for.
pub fn default_calendar(tag: &str) -> Calendar {
    for key in records().keys() {
        if let Some((t, cal)) = key.split_once('@') {
            if t == tag {
                return match cal {
                    "buddhist" => Calendar::Buddhist,
                    _ => Calendar::Persian,
                };
            }
        }
    }
    Calendar::Gregorian
}

const AVAILABLE_FIELD: usize = 19;
const INTERVAL_FIELD: usize = 23;

/// A list field merged through the chain: a `+` value lists the locale's own entries before those of its parent
/// not among them. An interval field starts with its fallback pattern.
fn merged(lines: &[&Vec<&'static str>], field: usize, head: bool) -> (&'static str, Vec<&'static str>) {
    let key = |e: &'static str| -> &'static str {
        if head {
            e.split('\u{3}').next().unwrap_or(e)
        } else {
            e.split('=').next().unwrap_or(e)
        }
    };
    let mut first = "";
    let mut out: Vec<&'static str> = Vec::new();
    let mut seen: Vec<&'static str> = Vec::new();
    for f in lines {
        let v = f.get(field).copied().unwrap_or("");
        if v.is_empty() {
            continue;
        }
        let (more, list) = match v.strip_prefix('+') {
            Some(l) => (true, l),
            None => (false, v),
        };
        let mut items = split(list, '|').into_iter();
        if head {
            let fb = items.next().unwrap_or("");
            if first.is_empty() {
                first = fb;
            }
        }
        for e in items.filter(|e| !e.is_empty()) {
            let k = key(e);
            if !seen.contains(&k) {
                seen.push(k);
                out.push(e);
            }
        }
        if !more {
            break;
        }
    }
    (first, out)
}

pub struct DateLocale {
    pub tag: &'static str,
    pub calendar: Calendar,
    /// Format abbreviated, wide, narrow; stand-alone abbreviated, wide, narrow.
    months: [Vec<&'static str>; 6],
    /// Format abbreviated, wide, narrow, short; stand-alone the same.
    days: [Vec<&'static str>; 8],
    /// AM/PM abbreviated, wide, narrow.
    ampm: [Vec<&'static str>; 3],
    /// Flexible day periods: format abbreviated, wide, narrow; stand-alone the same.
    periods: [Vec<(&'static str, &'static str)>; 6],
    eras: [Vec<&'static str>; 3],
    /// The 13 DateTimePatterns, each with its numbering override.
    pub patterns: Vec<(&'static str, Option<&'static str>)>,
    pub at_time: Vec<&'static str>,
    available: Vec<(&'static str, &'static str)>,
    append: Vec<&'static str>,
    field_names: Vec<&'static str>,
    hours: Vec<&'static str>,
    pub numbering: &'static str,
    /// The interval formats: the fallback, then each skeleton's entry.
    intervals: (&'static str, Vec<&'static str>),
    pub decimal: &'static str,
    /// The minus sign of the locale's numbers, which a negative year is written with.
    pub minus: String,
    /// Whether the time styles are made with the pattern generator, as SimpleDateFormat does when the data it found
    /// is for another language or lacks the locale's region.
    pub synthesize_time: bool,
}

fn parent_key(key: &'static str) -> Option<&'static str> {
    let (tag, cal) = match key.split_once('@') {
        Some((t, c)) => (t, Some(c)),
        None => (key, None),
    };
    let Some(p) = numbers::parent_tag(tag) else {
        // A language falls back to the root locale, which has no calendar of its own but the Gregorian one.
        return (cal.is_none() && tag != "root").then_some("root");
    };
    match cal {
        Some(c) => {
            let k = records().keys().find(|k| k.split_once('@') == Some((p, c))).copied();
            Some(k.unwrap_or(""))
        }
        None => Some(p),
    }
}

fn split(text: &'static str, sep: char) -> Vec<&'static str> {
    if text.is_empty() {
        Vec::new()
    } else {
        text.split(sep).collect()
    }
}

/// A generator is kept per locale, calendar, hour cycle and whether it serves an interval.
type GeneratorKey = (&'static str, u8, u8, bool);

thread_local! {
    static LOCALES: RefCell<HashMap<(&'static str, u8), Rc<DateLocale>>> = RefCell::new(HashMap::new());
    static GENERATORS: RefCell<HashMap<GeneratorKey, Rc<Generator>>> = RefCell::new(HashMap::new());
}

/// The date data of an available locale in a calendar.
pub fn locale(tag: &'static str, calendar: Calendar) -> Rc<DateLocale> {
    let ckey = (tag, calendar as u8);
    if let Some(l) = LOCALES.with(|c| c.borrow().get(&ckey).cloned()) {
        return l;
    }
    let first = match calendar {
        Calendar::Gregorian => Some(tag),
        _ => records()
            .keys()
            .find(|k| {
                k.split_once('@')
                    .is_some_and(|(t, c)| t == tag && c == calendar_key(calendar))
            })
            .copied(),
    };
    let mut lines: Vec<&Vec<&'static str>> = Vec::new();
    let mut key = first;
    while let Some(k) = key {
        if k.is_empty() {
            break;
        }
        if let Some(r) = records().get(k) {
            lines.push(r);
        }
        key = parent_key(k);
    }
    let field = |i: usize| -> &'static str {
        lines
            .iter()
            .find_map(|f| f.get(i).copied().filter(|v| !v.is_empty()))
            // `\u{4}`: the locale has no value where its parent has one.
            .filter(|v| *v != "\u{4}")
            .unwrap_or("")
    };
    let available: Vec<(&'static str, &'static str)> = merged(&lines, AVAILABLE_FIELD, false)
        .1
        .into_iter()
        .filter_map(|e| e.split_once('='))
        .collect();
    let groups = |i: usize| -> Vec<&'static str> { field(i).split(';').collect() };
    let names = |s: &'static str| split(s, '|');
    let ampm = groups(14);
    let periods = groups(15);
    let eras = groups(16);
    let pairs = |s: &'static str| -> Vec<(&'static str, &'static str)> {
        split(s, '|').into_iter().filter_map(|e| e.split_once('=')).collect()
    };
    let g = |v: &Vec<&'static str>, i: usize| v.get(i).copied().unwrap_or("");
    let number = numbers::locale(tag);
    let l = Rc::new(DateLocale {
        tag,
        calendar,
        months: std::array::from_fn(|i| names(field(i))),
        days: std::array::from_fn(|i| names(field(6 + i))),
        ampm: std::array::from_fn(|i| names(g(&ampm, i))),
        periods: std::array::from_fn(|i| pairs(g(&periods, i))),
        eras: std::array::from_fn(|i| names(g(&eras, i))),
        patterns: split(field(17), '|')
            .into_iter()
            .map(|p| match p.split_once('~') {
                Some((a, b)) => (a, Some(b)),
                None => (p, None),
            })
            .collect(),
        at_time: split(field(18), '|'),
        available,
        append: split(field(20), '|'),
        field_names: split(field(21), '|'),
        hours: split(field(22), ' '),
        synthesize_time: field(24) == "1",
        numbering: number.numbering,
        intervals: merged(&lines, INTERVAL_FIELD, true),
        decimal: number.decimal_symbol(),
        minus: number.minus_prefix(),
    });
    LOCALES.with(|c| c.borrow_mut().insert(ckey, l.clone()));
    l
}

fn calendar_key(c: Calendar) -> &'static str {
    match c {
        Calendar::Gregorian => "gregorian",
        Calendar::Buddhist => "buddhist",
        Calendar::Persian => "persian",
    }
}

impl DateLocale {
    /// The preferred hour character of the locale's region: `h`, `H`, `K` or `k`.
    pub fn default_hour(&self) -> char {
        match self.hours.first().copied() {
            Some("h") => 'h',
            Some("K") => 'K',
            Some("k") => 'k',
            _ => 'H',
        }
    }

    /// The interval formats: the fallback and each skeleton's entry.
    pub fn intervals(&self) -> (&'static str, Vec<&'static str>) {
        self.intervals.clone()
    }
}

// ---- DateTimePatternGenerator ---------------------------------------------------------------------------------

const ERA: usize = 0;
const YEAR: usize = 1;
const MONTH: usize = 3;
const WEEKDAY: usize = 6;
const DAYPERIOD: usize = 10;
const HOUR: usize = 11;
const MINUTE: usize = 12;
const SECOND: usize = 13;
const FRACTIONAL: usize = 14;
const FIELDS: usize = 16;

const NARROW: i32 = -0x101;
const SHORTER: i32 = -0x102;
const SHORT: i32 = -0x103;
const LONG: i32 = -0x104;
const NUMERIC: i32 = 0x100;
const DELTA: i32 = 0x10;

const EXTRA_FIELD: i32 = 0x10000;
const MISSING_FIELD: i32 = 0x1000;

/// `dtTypes`: pattern character, field, type, minimum length.
const TYPES: &[(u8, usize, i32, usize)] = &[
    (b'G', ERA, SHORT, 1),
    (b'G', ERA, LONG, 4),
    (b'G', ERA, NARROW, 5),
    (b'y', YEAR, NUMERIC, 1),
    (b'Y', YEAR, NUMERIC + DELTA, 1),
    (b'u', YEAR, NUMERIC + 2 * DELTA, 1),
    (b'r', YEAR, NUMERIC + 3 * DELTA, 1),
    (b'U', YEAR, SHORT, 1),
    (b'U', YEAR, LONG, 4),
    (b'U', YEAR, NARROW, 5),
    (b'Q', 2, NUMERIC, 1),
    (b'Q', 2, SHORT, 3),
    (b'Q', 2, LONG, 4),
    (b'Q', 2, NARROW, 5),
    (b'q', 2, NUMERIC + DELTA, 1),
    (b'q', 2, SHORT - DELTA, 3),
    (b'q', 2, LONG - DELTA, 4),
    (b'q', 2, NARROW - DELTA, 5),
    (b'M', MONTH, NUMERIC, 1),
    (b'M', MONTH, SHORT, 3),
    (b'M', MONTH, LONG, 4),
    (b'M', MONTH, NARROW, 5),
    (b'L', MONTH, NUMERIC + DELTA, 1),
    (b'L', MONTH, SHORT - DELTA, 3),
    (b'L', MONTH, LONG - DELTA, 4),
    (b'L', MONTH, NARROW - DELTA, 5),
    (b'l', MONTH, NUMERIC + DELTA, 1),
    (b'w', 4, NUMERIC, 1),
    (b'W', 5, NUMERIC, 1),
    (b'E', WEEKDAY, SHORT, 1),
    (b'E', WEEKDAY, LONG, 4),
    (b'E', WEEKDAY, NARROW, 5),
    (b'E', WEEKDAY, SHORTER, 6),
    (b'c', WEEKDAY, NUMERIC + 2 * DELTA, 1),
    (b'c', WEEKDAY, SHORT - 2 * DELTA, 3),
    (b'c', WEEKDAY, LONG - 2 * DELTA, 4),
    (b'c', WEEKDAY, NARROW - 2 * DELTA, 5),
    (b'c', WEEKDAY, SHORTER - 2 * DELTA, 6),
    (b'e', WEEKDAY, NUMERIC + DELTA, 1),
    (b'e', WEEKDAY, SHORT - DELTA, 3),
    (b'e', WEEKDAY, LONG - DELTA, 4),
    (b'e', WEEKDAY, NARROW - DELTA, 5),
    (b'e', WEEKDAY, SHORTER - DELTA, 6),
    (b'd', 9, NUMERIC, 1),
    (b'g', 9, NUMERIC + DELTA, 1),
    (b'D', 7, NUMERIC, 1),
    (b'F', 8, NUMERIC, 1),
    (b'a', DAYPERIOD, SHORT, 1),
    (b'a', DAYPERIOD, LONG, 4),
    (b'a', DAYPERIOD, NARROW, 5),
    (b'b', DAYPERIOD, SHORT - DELTA, 1),
    (b'b', DAYPERIOD, LONG - DELTA, 4),
    (b'b', DAYPERIOD, NARROW - DELTA, 5),
    (b'B', DAYPERIOD, SHORT - 3 * DELTA, 1),
    (b'B', DAYPERIOD, LONG - 3 * DELTA, 4),
    (b'B', DAYPERIOD, NARROW - 3 * DELTA, 5),
    (b'H', HOUR, NUMERIC + 10 * DELTA, 1),
    (b'k', HOUR, NUMERIC + 11 * DELTA, 1),
    (b'h', HOUR, NUMERIC, 1),
    (b'K', HOUR, NUMERIC + DELTA, 1),
    (b'J', HOUR, NUMERIC + 5 * DELTA, 1),
    (b'j', HOUR, NUMERIC + 6 * DELTA, 1),
    (b'C', HOUR, NUMERIC + 7 * DELTA, 1),
    (b'm', MINUTE, NUMERIC, 1),
    (b's', SECOND, NUMERIC, 1),
    (b'A', SECOND, NUMERIC + DELTA, 1),
    (b'S', FRACTIONAL, NUMERIC, 1),
    (b'v', 15, SHORT - 2 * DELTA, 1),
    (b'v', 15, LONG - 2 * DELTA, 4),
    (b'z', 15, SHORT, 1),
    (b'z', 15, LONG, 4),
    (b'Z', 15, NARROW - DELTA, 1),
    (b'Z', 15, LONG - DELTA, 4),
    (b'Z', 15, SHORT - DELTA, 5),
    (b'O', 15, SHORT - DELTA, 1),
    (b'O', 15, LONG - DELTA, 4),
    (b'V', 15, SHORT - DELTA, 1),
    (b'V', 15, LONG - DELTA, 2),
    (b'V', 15, LONG - 1 - DELTA, 3),
    (b'V', 15, LONG - 2 - DELTA, 4),
    (b'X', 15, NARROW - DELTA, 1),
    (b'X', 15, SHORT - DELTA, 2),
    (b'X', 15, LONG - DELTA, 4),
    (b'x', 15, NARROW - DELTA, 1),
    (b'x', 15, SHORT - DELTA, 2),
    (b'x', 15, LONG - DELTA, 4),
];

/// `FormatParser::set`: runs of one ASCII letter, every other character a token of its own.
fn tokens(pattern: &str) -> Vec<String> {
    let chars: Vec<char> = pattern.chars().collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i < chars.len() && out.len() < 50 {
        let c = chars[i];
        if c.is_ascii_alphabetic() {
            let mut j = i + 1;
            while j < chars.len() && chars[j] == c {
                j += 1;
            }
            out.push(chars[i..j].iter().collect());
            i = j;
        } else {
            out.push(c.to_string());
            i += 1;
        }
    }
    out
}

/// `getCanonicalIndex` (not strict).
fn canonical_index(s: &str) -> Option<usize> {
    let b = s.as_bytes();
    let ch = *b.first()?;
    if b.iter().any(|&c| c != ch) || !ch.is_ascii() {
        return None;
    }
    let len = s.len();
    let mut i = 0;
    let mut best = None;
    while i < TYPES.len() {
        if TYPES[i].0 != ch {
            i += 1;
            continue;
        }
        best = Some(i);
        if i + 1 >= TYPES.len() || TYPES[i].0 != TYPES[i + 1].0 {
            return Some(i);
        }
        if TYPES[i + 1].3 <= len {
            i += 1;
            continue;
        }
        return Some(i);
    }
    best
}

fn is_quote(s: &str) -> bool {
    s.starts_with('\'')
}

/// `getQuoteLiteral`: the quoted text starting at `*i`, quotes kept.
fn quote_literal(items: &[String], i: &mut usize) -> String {
    let mut j = *i;
    let mut q = String::new();
    if items[j].starts_with('\'') {
        q.push_str(&items[j]);
        j += 1;
    }
    while j < items.len() {
        if items[j].starts_with('\'') {
            if j + 1 < items.len() && items[j + 1].starts_with('\'') {
                q.push_str(&items[j]);
                q.push_str(&items[j + 1]);
                j += 2;
                continue;
            }
            q.push_str(&items[j]);
            break;
        }
        q.push_str(&items[j]);
        j += 1;
    }
    *i = j;
    q
}

/// `isPatternSeparator`, with ICU's reading of `items[i]` for the dot.
fn is_separator(field: &str, items: &[String]) -> bool {
    field.chars().enumerate().all(|(i, c)| {
        matches!(c, '\'' | '\\' | ' ' | ':' | '"' | ',' | '-') || items.get(i).is_some_and(|it| it.starts_with('.'))
    })
}

#[derive(Clone, Copy, PartialEq, Default)]
struct Fields {
    chars: [u8; FIELDS],
    lengths: [u8; FIELDS],
}

impl Fields {
    fn populate(&mut self, f: usize, c: u8, len: usize) {
        self.chars[f] = c;
        self.lengths[f] = len as u8;
    }
    fn clear(&mut self, f: usize) {
        self.chars[f] = 0;
        self.lengths[f] = 0;
    }
    fn is_empty(&self, f: usize) -> bool {
        self.lengths[f] == 0
    }
    fn text(&self) -> String {
        let mut s = String::new();
        for f in 0..FIELDS {
            for _ in 0..self.lengths[f] {
                s.push(self.chars[f] as char);
            }
        }
        s
    }
    fn first_char(&self) -> u8 {
        (0..FIELDS).find(|&f| self.lengths[f] != 0).map_or(0, |f| self.chars[f])
    }
}

#[derive(Clone, Copy, PartialEq, Default)]
struct Skeleton {
    ty: [i32; FIELDS],
    original: Fields,
    base: Fields,
    added_day_period: bool,
}

impl Skeleton {
    /// `DateTimeMatcher::set`.
    fn of(pattern: &str) -> Skeleton {
        let mut s = Skeleton::default();
        let items = tokens(pattern);
        let mut i = 0;
        while i < items.len() {
            let value = &items[i];
            if is_quote(value) {
                quote_literal(&items, &mut i);
                i += 1;
                continue;
            }
            if let Some(ci) = canonical_index(value) {
                let (pc, field, ty, min) = TYPES[ci];
                s.original.populate(field, value.as_bytes()[0], value.len());
                s.base.populate(field, pc, min);
                s.ty[field] = if ty > 0 { ty + value.len() as i32 } else { ty };
            }
            i += 1;
        }
        if !s.original.is_empty(MINUTE) && !s.original.is_empty(FRACTIONAL) && s.original.is_empty(SECOND) {
            s.original.populate(SECOND, b's', 1);
            s.base.populate(SECOND, b's', 1);
            s.ty[SECOND] = NUMERIC + 1;
        }
        if !s.original.is_empty(HOUR) {
            let hc = s.original.chars[HOUR];
            if hc == b'h' || hc == b'K' {
                if s.original.is_empty(DAYPERIOD) {
                    s.original.populate(DAYPERIOD, b'a', 1);
                    s.base.populate(DAYPERIOD, b'a', 1);
                    s.ty[DAYPERIOD] = SHORT;
                    s.added_day_period = true;
                }
            } else {
                s.original.clear(DAYPERIOD);
                s.base.clear(DAYPERIOD);
                s.ty[DAYPERIOD] = 0;
            }
        }
        s
    }

    fn mask(&self) -> i32 {
        (0..FIELDS).filter(|&f| self.ty[f] != 0).fold(0, |m, f| m | (1 << f))
    }

    /// `getDistance`: the distance and the missing and extra fields.
    fn distance(&self, other: &Skeleton, include: i32) -> (i32, i32, i32) {
        let (mut result, mut missing, mut extra) = (0, 0, 0);
        for f in 0..FIELDS {
            let mine = if include & (1 << f) == 0 { 0 } else { self.ty[f] };
            let theirs = other.ty[f];
            if mine == theirs {
                continue;
            }
            if mine == 0 {
                result += EXTRA_FIELD;
                extra |= 1 << f;
            } else if theirs == 0 {
                result += MISSING_FIELD;
                missing |= 1 << f;
            } else {
                result += (mine - theirs).abs();
            }
        }
        (result, missing, extra)
    }

    /// `PtnSkeleton::getSkeleton`.
    pub fn text(&self) -> String {
        let mut t = self.original.text();
        if self.added_day_period {
            if let Some(p) = t.find('a') {
                t.remove(p);
            }
        }
        t
    }
}

/// The skeleton of a pattern, as `DateTimePatternGenerator::staticGetSkeleton` gives it.
pub fn skeleton_of(pattern: &str) -> String {
    Skeleton::of(pattern).text()
}

struct Elem {
    base: String,
    skeleton: Skeleton,
    pattern: String,
    specified: bool,
}

pub struct Generator {
    boot: Vec<Vec<Elem>>,
    append: Vec<String>,
    names: Vec<String>,
    date_time: [String; 4],
    decimal: String,
    default_hour: u8,
    allowed: Vec<String>,
}

fn bucket(c: u8) -> Option<usize> {
    match c {
        b'A'..=b'Z' => Some((c - b'A') as usize),
        b'a'..=b'z' => Some(26 + (c - b'a') as usize),
        _ => None,
    }
}

/// `SimpleFormatter`: `{0}`, `{1}`, … replaced; an apostrophe quotes only before a brace, and `''` is one.
pub fn simple_format(pattern: &str, args: &[&str]) -> String {
    let c: Vec<char> = pattern.chars().collect();
    let mut out = String::new();
    let mut i = 0;
    while i < c.len() {
        if c[i] == '\'' {
            if i + 1 < c.len() && c[i + 1] == '\'' {
                out.push('\'');
                i += 2;
                continue;
            }
            if i + 1 < c.len() && (c[i + 1] == '{' || c[i + 1] == '}') {
                let mut j = i + 1;
                while j < c.len() && c[j] != '\'' {
                    out.push(c[j]);
                    j += 1;
                }
                i = j + 1;
                continue;
            }
            out.push('\'');
            i += 1;
            continue;
        }
        if c[i] == '{' {
            let mut j = i + 1;
            let mut n = 0usize;
            while j < c.len() && c[j].is_ascii_digit() {
                n = n * 10 + c[j].to_digit(10).unwrap_or(0) as usize;
                j += 1;
            }
            if j < c.len() && c[j] == '}' && j > i + 1 {
                out.push_str(args.get(n).copied().unwrap_or(""));
                i = j + 1;
                continue;
            }
        }
        out.push(c[i]);
        i += 1;
    }
    out
}

const FIX_FRACTIONAL: i32 = 1;
const USES_CAP_J: i32 = 2;

impl Generator {
    fn new(l: &DateLocale, hour: Option<char>, standard: bool) -> Generator {
        let mut g = Generator {
            boot: (0..52).map(|_| Vec::new()).collect(),
            append: l.append.iter().map(|s| s.to_string()).collect(),
            names: l.field_names.iter().map(|s| s.to_string()).collect(),
            date_time: std::array::from_fn(|i| {
                l.at_time
                    .get(i)
                    .or_else(|| l.patterns.get(9 + i).map(|p| &p.0))
                    .map_or("{1} {0}".to_string(), |s| s.to_string())
            }),
            decimal: l.decimal.to_string(),
            default_hour: hour.unwrap_or_else(|| l.default_hour()) as u8,
            allowed: l.hours.iter().skip(1).map(|s| s.to_string()).collect(),
        };
        for c in "GyQMwWEDFdaHmsSv".chars() {
            g.add(&c.to_string(), None, false);
        }
        if standard {
            for p in l.patterns.iter().take(8) {
                g.add(p.0, None, false);
            }
        }
        for (k, p) in &l.available {
            g.add(p, Some(k), true);
        }
        g
    }

    fn by_base(&self, base: &str) -> Option<(&str, bool)> {
        let b = bucket(*base.as_bytes().first()?)?;
        self.boot[b]
            .iter()
            .find(|e| e.base == base)
            .map(|e| (e.pattern.as_str(), e.specified))
    }

    /// `getPatternFromSkeleton`: the pattern and, when it came with a skeleton, that skeleton.
    fn by_skeleton(&self, s: &Skeleton) -> Option<(&str, Option<Skeleton>)> {
        let b = bucket(s.base.first_char())?;
        self.boot[b]
            .iter()
            .find(|e| e.skeleton.original == s.original)
            .map(|e| (e.pattern.as_str(), e.specified.then_some(e.skeleton)))
    }

    /// `addPatternWithOptionalSkeleton`.
    fn add(&mut self, pattern: &str, skeleton: Option<&str>, override_: bool) {
        let s = Skeleton::of(skeleton.unwrap_or(pattern));
        let base = s.base.text();
        if let Some((_, specified)) = self.by_base(&base) {
            if !override_ && (!specified || skeleton.is_some()) {
                return;
            }
        }
        if let Some((_, spec)) = self.by_skeleton(&s) {
            if !override_ || (skeleton.is_some() && spec.is_some()) {
                return;
            }
        }
        let Some(b) = bucket(base.as_bytes().first().copied().unwrap_or(0)) else {
            return;
        };
        let list = &mut self.boot[b];
        if let Some(e) = list.iter_mut().find(|e| e.base == base && e.skeleton.ty == s.ty) {
            e.pattern = pattern.to_string();
            e.specified = skeleton.is_some();
            return;
        }
        list.push(Elem {
            base,
            skeleton: s,
            pattern: pattern.to_string(),
            specified: skeleton.is_some(),
        });
    }

    /// `getBestRaw`: the closest pattern, its specified skeleton, and the missing and extra fields.
    fn best_raw(&self, source: &Skeleton, include: i32) -> (String, Option<Skeleton>, i32, i32) {
        let mut best_distance = i32::MAX;
        let mut best_missing = -1;
        let mut best: Option<&Elem> = None;
        let (mut missing, mut extra) = (0, 0);
        'outer: for list in &self.boot {
            for e in list {
                let (d, m, x) = source.distance(&e.skeleton, include);
                if d < best_distance || (d == best_distance && best_missing < m) {
                    best_distance = d;
                    best_missing = m;
                    best = Some(e);
                    (missing, extra) = (m, x);
                    if d == 0 {
                        break 'outer;
                    }
                }
            }
        }
        match best {
            // The pattern found is looked up again by its skeleton, as ICU does: the first entry with it.
            Some(e) => match self.by_skeleton(&e.skeleton) {
                Some((p, spec)) => (p.to_string(), spec, missing, extra),
                None => (e.pattern.clone(), None, missing, extra),
            },
            None => (String::new(), None, missing, extra),
        }
    }

    /// `mapSkeletonMetacharacters`.
    fn map_meta(&self, form: &str, flags: &mut i32) -> String {
        let c: Vec<char> = form.chars().collect();
        let mut out = String::new();
        let mut quoted = false;
        let mut i = 0;
        while i < c.len() {
            let ch = c[i];
            if ch == '\'' {
                quoted = !quoted;
            } else if !quoted {
                if ch == 'j' || ch == 'C' {
                    let mut extra = 0;
                    while i + 1 < c.len() && c[i + 1] == ch {
                        extra += 1;
                        i += 1;
                    }
                    let hour_len = 1 + (extra & 1);
                    let mut period_len = if extra < 2 { 1 } else { 3 + (extra >> 1) };
                    let mut hour = 'h';
                    let mut period = 'a';
                    if ch == 'j' {
                        hour = self.default_hour as char;
                    } else {
                        let best = self.allowed.first().map(String::as_str).unwrap_or("H");
                        hour = match best {
                            "H" | "HB" | "Hb" => 'H',
                            "K" | "KB" | "Kb" => 'K',
                            "k" => 'k',
                            _ => hour,
                        };
                        period = match best {
                            "HB" | "hB" | "KB" => 'B',
                            "Hb" | "hb" | "Kb" => 'b',
                            _ => period,
                        };
                    }
                    if hour == 'H' || hour == 'k' {
                        period_len = 0;
                    }
                    for _ in 0..period_len {
                        out.push(period);
                    }
                    for _ in 0..hour_len {
                        out.push(hour);
                    }
                } else if ch == 'J' {
                    out.push('H');
                    *flags |= USES_CAP_J;
                } else {
                    out.push(ch);
                }
            }
            i += 1;
        }
        out
    }

    /// `adjustFieldTypes`.
    fn adjust(&self, pattern: &str, req: &Skeleton, spec: Option<&Skeleton>, flags: i32, hour_length: bool) -> String {
        let items = tokens(pattern);
        let mut out = String::new();
        let mut i = 0;
        while i < items.len() {
            let field = &items[i];
            if is_quote(field) {
                out.push_str(&quote_literal(&items, &mut i));
                i += 1;
                continue;
            }
            if is_separator(field, &items) {
                out.push_str(field);
                i += 1;
                continue;
            }
            let Some(ci) = canonical_index(field) else {
                out.push_str(field);
                i += 1;
                continue;
            };
            let (_, ty_field, row_type, _) = TYPES[ci];
            let mut f = field.clone();
            if flags & FIX_FRACTIONAL != 0 && ty_field == SECOND {
                f.push_str(&self.decimal);
                for _ in 0..req.original.lengths[FRACTIONAL] {
                    f.push(req.original.chars[FRACTIONAL] as char);
                }
            } else if req.ty[ty_field] != 0 {
                let req_char = req.original.chars[ty_field];
                let mut req_len = req.original.lengths[ty_field] as usize;
                if req_char == b'E' && req_len < 3 {
                    req_len = 3;
                }
                let mut adj = req_len;
                if (ty_field == HOUR && !hour_length) || ty_field == MINUTE || ty_field == SECOND {
                    adj = field.len();
                } else if let Some(sp) = spec.filter(|_| req_char != b'c' && req_char != b'e') {
                    let skel_len = sp.original.lengths[ty_field] as usize;
                    let pat_numeric = row_type > 0;
                    let req_numeric = req.ty[ty_field] > 0;
                    if skel_len == req_len || pat_numeric != req_numeric {
                        adj = field.len();
                    }
                }
                let keep = ty_field == HOUR
                    || ty_field == MONTH
                    || ty_field == WEEKDAY
                    || (ty_field == YEAR && req_char != b'Y');
                let mut c = if keep { field.as_bytes()[0] } else { req_char };
                if c == b'E' && adj < 3 {
                    c = b'e';
                }
                if ty_field == HOUR && self.default_hour != 0 {
                    let d = self.default_hour;
                    if flags & USES_CAP_J != 0 || req_char == d {
                        c = d;
                    } else if req_char == b'h' && d == b'K' {
                        c = b'K';
                    } else if req_char == b'H' && d == b'k' {
                        c = b'k';
                    } else if req_char == b'k' && d == b'H' {
                        c = b'H';
                    } else if req_char == b'K' && d == b'h' {
                        c = b'h';
                    }
                }
                f = std::iter::repeat_n(c as char, adj).collect();
            }
            out.push_str(&f);
            i += 1;
        }
        out
    }

    fn best_appending(&self, req: &Skeleton, missing_fields: i32, flags: i32, hour_length: bool) -> String {
        if missing_fields == 0 {
            return String::new();
        }
        let (p, mut spec, mut missing, _) = self.best_raw(req, missing_fields);
        let mut result = self.adjust(&p, req, spec.as_ref(), flags, hour_length);
        let mut last = 0;
        const SEC_FRAC: i32 = (1 << SECOND) | (1 << FRACTIONAL);
        while missing != 0 {
            if last == missing {
                break;
            }
            if missing & SEC_FRAC == 1 << FRACTIONAL && missing_fields & SEC_FRAC == SEC_FRAC {
                result = self.adjust(&result, req, spec.as_ref(), flags | FIX_FRACTIONAL, hour_length);
                missing &= !(1 << FRACTIONAL);
                continue;
            }
            let starting = missing;
            let (p, s2, m2, _) = self.best_raw(req, missing);
            spec = s2;
            missing = m2;
            let temp = self.adjust(&p, req, spec.as_ref(), flags, hour_length);
            let found = starting & !missing;
            let top = top_bit(found);
            if let Some(f) = self.append.get(top).filter(|f| !f.is_empty()) {
                let name = format!("'{}'", self.names.get(top).map(String::as_str).unwrap_or(""));
                result = simple_format(f, &[&result, &temp, &name]);
            }
            last = missing;
        }
        result
    }

    /// `getBestPattern` with `UDATPG_MATCH_HOUR_FIELD_LENGTH` when `hour_length`.
    /// The hour character the generator puts for `j`.
    pub fn default_hour(&self) -> char {
        self.default_hour as char
    }

    pub fn best_pattern(&self, form: &str, hour_length: bool) -> String {
        let mut flags = 0;
        let mapped = self.map_meta(form, &mut flags);
        let req = Skeleton::of(&mapped);
        let (best, spec, missing, extra) = self.best_raw(&req, -1);
        if missing == 0 && extra == 0 {
            return self.adjust(&best, &req, spec.as_ref(), flags, hour_length);
        }
        let needed = req.mask();
        let date_mask = (1 << DAYPERIOD) - 1;
        let time_mask = (1 << FIELDS) - 1 - date_mask;
        let date = self.best_appending(&req, needed & date_mask, flags, hour_length);
        let time = self.best_appending(&req, needed & time_mask, flags, hour_length);
        if date.is_empty() {
            return time;
        }
        if time.is_empty() {
            return date;
        }
        let month = req.base.lengths[MONTH];
        let style = if month == 4 {
            if req.base.lengths[WEEKDAY] > 0 {
                0
            } else {
                1
            }
        } else if month == 3 {
            2
        } else {
            3
        };
        simple_format(&self.date_time[style], &[&time, &date])
    }
}

fn top_bit(mask: i32) -> usize {
    if mask == 0 {
        return 0;
    }
    let i = 32 - mask.leading_zeros() as usize;
    (i - 1).min(15)
}

/// The pattern generator of a locale: its hour cycle set by an `hc` keyword, and without the standard patterns
/// when `standard` is false (`createInstanceNoStdPat`).
pub fn generator(l: &Rc<DateLocale>, hour: Option<char>, standard: bool) -> Rc<Generator> {
    let key = (l.tag, l.calendar as u8, hour.map_or(0, |c| c as u8), standard);
    if let Some(g) = GENERATORS.with(|c| c.borrow().get(&key).cloned()) {
        return g;
    }
    let g = Rc::new(Generator::new(l, hour, standard));
    GENERATORS.with(|c| c.borrow_mut().insert(key, g.clone()));
    g
}

// ---- calendars --------------------------------------------------------------------------------------------------

/// The fields of a moment in a calendar, as ICU's Calendar computes them from the local time.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Moment {
    pub era: i64,
    pub year: i64,
    pub extended_year: i64,
    pub month: i64,
    pub day: i64,
    /// Sunday 1 … Saturday 7.
    pub weekday: i64,
    pub hour: i64,
    pub minute: i64,
    pub second: i64,
    pub millisecond: i64,
    pub offset: i32,
    pub dst: i32,
    pub utc: f64,
}

const PERSIAN_NON_LEAP: [i64; 78] = [
    1502, 1601, 1634, 1667, 1700, 1733, 1766, 1799, 1832, 1865, 1898, 1931, 1964, 1997, 2030, 2059, 2063, 2096, 2129,
    2158, 2162, 2191, 2195, 2224, 2228, 2257, 2261, 2290, 2294, 2323, 2327, 2356, 2360, 2389, 2393, 2422, 2426, 2455,
    2459, 2488, 2492, 2521, 2525, 2554, 2558, 2587, 2591, 2620, 2624, 2653, 2657, 2686, 2690, 2719, 2723, 2748, 2752,
    2756, 2781, 2785, 2789, 2818, 2822, 2847, 2851, 2855, 2880, 2884, 2888, 2913, 2917, 2921, 2946, 2950, 2954, 2979,
    2983, 2987,
];

fn persian_first(year: i64) -> i64 {
    let mut jd = 365 * (year - 1) + (8 * year + 21).div_euclid(33);
    if year > PERSIAN_NON_LEAP[0] && PERSIAN_NON_LEAP.contains(&(year - 1)) {
        jd -= 1;
    }
    jd
}

/// The days of the Persian year before each month.
const PERSIAN_DAYS: [i64; 12] = [0, 31, 62, 93, 124, 155, 186, 216, 246, 276, 306, 336];

/// The earliest time a Buddhist calendar (which keeps the Julian calendar before 1582) is written the same.
const GREGORIAN_CUTOVER: f64 = -12_219_292_800_000.0;

/// The Julian calendar's extended year, month (from 0) and day of a day number, as ICU's GregorianCalendar computes
/// them before its cutover.
fn julian_fields(days: i64) -> (i64, i64, i64) {
    const JAN1_1_JULIAN_DAY: i64 = 1_721_426;
    let julian_day = days + 2_440_588;
    let epoch_day = julian_day - (JAN1_1_JULIAN_DAY - 2);
    let eyear = (4 * epoch_day + 1464).div_euclid(1461);
    let jan_first = 365 * (eyear - 1) + (eyear - 1).div_euclid(4);
    let day_of_year = epoch_day - jan_first;
    let leap = eyear & 3 == 0;
    let march1 = if leap { 60 } else { 59 };
    let correction = if day_of_year >= march1 {
        if leap {
            1
        } else {
            2
        }
    } else {
        0
    };
    let month = (12 * (day_of_year + correction) + 6) / 367;
    const DAYS: [i64; 12] = [0, 31, 59, 90, 120, 151, 181, 212, 243, 273, 304, 334];
    let before = DAYS[month as usize] + i64::from(leap && month >= 2);
    (eyear, month, day_of_year - before + 1)
}

pub fn moment(calendar: Calendar, zone: &Tz, utc: f64) -> Result<Moment, Unsupported> {
    let (raw, dst) = zone.offset(utc);
    let local = utc as i64 + raw as i64 + dst as i64;
    let days = local.div_euclid(86_400_000);
    let ms = local.rem_euclid(86_400_000);
    let (y, m, d, dow) = tz::day_to_fields(days);
    let mut mo = Moment {
        era: if y > 0 { 1 } else { 0 },
        year: if y > 0 { y } else { 1 - y },
        extended_year: y,
        month: m,
        day: d,
        weekday: dow,
        hour: ms / 3_600_000,
        minute: ms / 60_000 % 60,
        second: ms / 1000 % 60,
        millisecond: ms % 1000,
        offset: raw + dst,
        dst,
        utc,
    };
    match calendar {
        Calendar::Gregorian => {}
        Calendar::Buddhist => {
            // ICU's Buddhist calendar keeps the Julian calendar before the Gregorian cutover.
            if (days as f64) < (GREGORIAN_CUTOVER / 86_400_000.0).floor() {
                let (jy, jm, jd) = julian_fields(days);
                mo.extended_year = jy;
                mo.month = jm;
                mo.day = jd;
                mo.year = jy + 543;
            } else {
                mo.year = y + 543;
            }
            mo.era = 0;
        }
        Calendar::Persian => {
            let julian = days + 2_440_588;
            let since = julian - 1_948_320;
            let mut year = (33 * since + 3).div_euclid(12_053) + 1;
            let mut doy = since - persian_first(year);
            if doy == 365 && year >= PERSIAN_NON_LEAP[0] && PERSIAN_NON_LEAP.contains(&year) {
                year += 1;
                doy = 0;
            }
            let month = if doy < 216 { doy / 31 } else { (doy - 6) / 30 };
            mo.era = 0;
            mo.year = year;
            mo.extended_year = year;
            mo.month = month;
            mo.day = doy + 1 - PERSIAN_DAYS[month as usize];
        }
    }
    Ok(mo)
}

// ---- day periods ------------------------------------------------------------------------------------------------

const PERIOD_NAMES: [&str; 12] = [
    "midnight",
    "noon",
    "morning1",
    "afternoon1",
    "evening1",
    "night1",
    "morning2",
    "afternoon2",
    "evening2",
    "night2",
    "am",
    "pm",
];

struct PeriodRules {
    hours: [usize; 24],
    midnight: bool,
    noon: bool,
}

fn period_rules(tag: &str) -> Option<PeriodRules> {
    let mut name = tag.replace('-', "_");
    let set = loop {
        if let Ok(i) = data::DAY_PERIOD_LOCALES.binary_search_by(|(k, _)| (*k).cmp(&name)) {
            break data::DAY_PERIOD_LOCALES[i].1;
        }
        match name.rfind('_') {
            Some(i) => name.truncate(i),
            None => return None,
        }
    };
    let text = data::DAY_PERIOD_RULES.iter().find(|(k, _)| *k == set)?.1;
    let mut r = PeriodRules {
        hours: [usize::MAX; 24],
        midnight: false,
        noon: false,
    };
    for rule in text.split(',') {
        if let Some((name, _)) = rule.split_once('@') {
            match name {
                "midnight" => r.midnight = true,
                "noon" => r.noon = true,
                _ => {}
            }
            continue;
        }
        let (name, range) = rule.split_once('=')?;
        let (from, before) = range.split_once('-')?;
        let (from, before): (usize, usize) = (from.parse().ok()?, before.parse().ok()?);
        let p = PERIOD_NAMES.iter().position(|n| *n == name)?;
        let (from, before) = (from / 60 % 24, before / 60 % 24);
        let mut h = from;
        loop {
            r.hours[h] = p;
            h = (h + 1) % 24;
            if h == before {
                break;
            }
        }
    }
    if r.hours[0] == usize::MAX {
        return None;
    }
    Some(r)
}

// ---- writing a pattern ------------------------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq)]
pub struct Part {
    pub kind: &'static str,
    pub text: String,
}

/// What writes a time zone field: given the pattern character, its count and the moment.
pub type ZoneWriter<'a> = &'a dyn Fn(char, usize, &Moment) -> Result<String, Unsupported>;

pub struct Writer<'a> {
    pub locale: &'a DateLocale,
    /// The digits of the numbering system, when not `0`–`9`.
    pub digits: Option<&'a [char]>,
    pub zone: ZoneWriter<'a>,
}

fn kind_of(c: char) -> &'static str {
    match c {
        'G' => "era",
        'y' | 'u' | 'Y' => "year",
        'M' | 'L' => "month",
        'd' => "day",
        'h' | 'H' | 'k' | 'K' => "hour",
        'm' => "minute",
        's' => "second",
        'S' => "fractionalSecond",
        'E' | 'c' | 'e' => "weekday",
        'a' | 'b' | 'B' => "dayPeriod",
        'z' | 'Z' | 'v' | 'V' | 'O' | 'X' | 'x' => "timeZoneName",
        'r' => "relatedYear",
        'U' => "yearName",
        _ => "literal",
    }
}

/// Whether a pattern has a field of a character outside quoted text.
fn has_field(pattern: &str, ch: char) -> bool {
    let mut quoted = false;
    for c in pattern.chars() {
        if c == '\'' {
            quoted = !quoted;
        } else if !quoted && c == ch {
            return true;
        }
    }
    false
}

fn roman_low(n: i64) -> Option<String> {
    const R: [&str; 12] = ["i", "ii", "iii", "iv", "v", "vi", "vii", "viii", "ix", "x", "xi", "xii"];
    R.get((n - 1) as usize).map(|s| s.to_string())
}

impl Writer<'_> {
    fn number(&self, value: i64, min: usize, max: usize) -> String {
        let mut s = value.abs().to_string();
        if s.len() > max {
            s = s[s.len() - max..].to_string();
        }
        while s.len() < min {
            s.insert(0, '0');
        }
        if let Some(d) = self.digits {
            s = s.chars().map(|c| d[c.to_digit(10).unwrap_or(0) as usize]).collect();
        }
        if value < 0 {
            s.insert_str(0, &self.locale.minus);
        }
        s
    }

    fn sym(list: &[&'static str], i: i64) -> String {
        list.get(i as usize).copied().unwrap_or("").to_string()
    }

    fn period(&self, width: usize, p: usize) -> Option<&'static str> {
        self.locale.periods[width]
            .iter()
            .find(|(k, _)| *k == PERIOD_NAMES[p])
            .map(|(_, v)| *v)
    }

    /// `SimpleDateFormat::subFormat`.
    fn field(&self, ch: char, count: usize, m: &Moment, pattern: &str, overrides: &str) -> Result<String, Unsupported> {
        let l = self.locale;
        let width = |count: usize| -> usize {
            match count {
                4 => 1,
                5 => 2,
                _ => 0,
            }
        };
        let month_override = overrides.split(';').any(|o| o == "M=romanlow");
        Ok(match ch {
            'G' => match count {
                5 => Self::sym(&l.eras[2], m.era),
                4 => Self::sym(&l.eras[1], m.era),
                _ => Self::sym(&l.eras[0], m.era),
            },
            'y' => {
                if count == 2 {
                    self.number(m.year, 2, 2)
                } else {
                    self.number(m.year, count, 10)
                }
            }
            'u' => self.number(m.extended_year, count, 10),
            'M' | 'L' => {
                let base = if ch == 'M' { 0 } else { 3 };
                match count {
                    5 => Self::sym(&l.months[base + 2], m.month),
                    4 => Self::sym(&l.months[base + 1], m.month),
                    3 => Self::sym(&l.months[base], m.month),
                    _ if month_override => roman_low(m.month + 1).unwrap_or_default(),
                    _ => self.number(m.month + 1, count, 10),
                }
            }
            'd' => self.number(m.day, count, 10),
            'k' => self.number(if m.hour == 0 { 24 } else { m.hour }, count, 10),
            'H' => self.number(m.hour, count, 10),
            'm' => self.number(m.minute, count, 10),
            's' => self.number(m.second, count, 10),
            'S' => {
                let mut v = m.millisecond;
                if count == 1 {
                    v /= 100;
                } else if count == 2 {
                    v /= 10;
                }
                let mut s = self.number(v, count.min(3), 10);
                if count > 3 {
                    s.push_str(&self.number(0, count - 3, 10));
                }
                s
            }
            'E' | 'e' | 'c' => {
                if ch != 'E' && count < 3 {
                    return Err(format!("the pattern field {}", ch.to_string().repeat(count)));
                }
                let base = if ch == 'c' { 4 } else { 0 };
                let w = match count {
                    5 => 2,
                    4 => 1,
                    6 => 3,
                    _ => 0,
                };
                Self::sym(&l.days[base + w], m.weekday - 1)
            }
            'a' => {
                let pm = (m.hour >= 12) as i64;
                Self::sym(&l.ampm[width(count)], pm)
            }
            'h' => {
                let h = m.hour % 12;
                self.number(if h == 0 { 12 } else { h }, count, 10)
            }
            'K' => self.number(m.hour % 12, count, 10),
            'b' => {
                let has_minute = has_field(pattern, 'm');
                let has_second = has_field(pattern, 's');
                let w = if count <= 3 {
                    0
                } else if count == 5 {
                    2
                } else {
                    1
                };
                let exact = m.hour == 12 && (!has_minute || m.minute == 0) && (!has_second || m.second == 0);
                match exact.then(|| self.period(w, 1)).flatten() {
                    Some(s) => s.to_string(),
                    None => return self.field('a', count, m, pattern, overrides),
                }
            }
            'B' => {
                let Some(rules) = period_rules(l.tag) else {
                    return self.field('a', count, m, pattern, overrides);
                };
                let minute = if has_field(pattern, 'm') { m.minute } else { 0 };
                let second = if has_field(pattern, 's') { m.second } else { 0 };
                let w = if count <= 3 {
                    0
                } else if count == 5 {
                    2
                } else {
                    1
                };
                let mut p = if m.hour == 0 && minute == 0 && second == 0 && rules.midnight {
                    0
                } else if m.hour == 12 && minute == 0 && second == 0 && rules.noon {
                    1
                } else {
                    rules.hours[m.hour as usize]
                };
                let mut text = if p >= 10 || p == 0 { None } else { self.period(w, p) };
                if text.is_none() && (p == 0 || p == 1) {
                    p = rules.hours[m.hour as usize];
                    text = if p >= 10 { None } else { self.period(w, p) };
                }
                match text {
                    Some(t) if p < 10 => t.to_string(),
                    _ => return self.field('a', count, m, pattern, overrides),
                }
            }
            'z' | 'Z' | 'v' | 'V' | 'O' | 'X' | 'x' => (self.zone)(ch, count, m)?,
            other => return Err(format!("the pattern field {}", other.to_string().repeat(count))),
        })
    }

    /// The parts a pattern writes for a moment, as `formatToParts` gives them.
    pub fn parts(&self, pattern: &str, m: &Moment, overrides: &str) -> Result<Vec<Part>, Unsupported> {
        Ok(self
            .pieces(pattern, m, overrides)?
            .into_iter()
            .map(|(p, _)| p)
            .collect())
    }

    /// The parts with the pattern character of each field (`None` for literal text).
    pub fn pieces(&self, pattern: &str, m: &Moment, overrides: &str) -> Result<Vec<(Part, Option<char>)>, Unsupported> {
        let mut parts: Vec<(Part, Option<char>)> = Vec::new();
        let literal = |parts: &mut Vec<(Part, Option<char>)>, c: char| match parts.last_mut() {
            Some((p, None)) => p.text.push(c),
            _ => parts.push((
                Part {
                    kind: "literal",
                    text: c.to_string(),
                },
                None,
            )),
        };
        let chars: Vec<char> = pattern.chars().collect();
        let mut quoted = false;
        let mut i = 0;
        while i < chars.len() {
            let c = chars[i];
            if c == '\'' {
                if i + 1 < chars.len() && chars[i + 1] == '\'' {
                    literal(&mut parts, '\'');
                    i += 2;
                    continue;
                }
                quoted = !quoted;
                i += 1;
                continue;
            }
            if !quoted && c.is_ascii_alphabetic() {
                let mut j = i + 1;
                while j < chars.len() && chars[j] == c {
                    j += 1;
                }
                let count = j - i;
                if c != 'l' {
                    let text = self.field(c, count, m, pattern, overrides)?;
                    let kind = kind_of(c);
                    if kind == "literal" {
                        return Err(format!("the pattern field {}", c.to_string().repeat(count)));
                    }
                    if !text.is_empty() {
                        parts.push((Part { kind, text }, Some(c)));
                    }
                }
                i = j;
                continue;
            }
            literal(&mut parts, c);
            i += 1;
        }
        Ok(parts)
    }
}
