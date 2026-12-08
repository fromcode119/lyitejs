//! The numbers `Intl.NumberFormat` writes, as ICU 78 writes them in Node 22: the locale data of
//! `intl_number_data`, plural rules, decimal rounding, grouping, patterns and compact forms. Text in, parts out;
//! `number_format.rs` is the JavaScript side.

use super::intl_number_data as data;
use std::cell::{OnceCell, RefCell};
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::OnceLock;

// ---- plural rules ---------------------------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Plural {
    Zero,
    One,
    Two,
    Few,
    Many,
    Other,
}

impl Plural {
    const ALL: [Plural; 6] = [
        Plural::Zero,
        Plural::One,
        Plural::Two,
        Plural::Few,
        Plural::Many,
        Plural::Other,
    ];

    pub(super) fn named(name: &str) -> Option<Plural> {
        Plural::ALL.into_iter().find(|p| p.name() == name)
    }

    pub fn name(self) -> &'static str {
        match self {
            Plural::Zero => "zero",
            Plural::One => "one",
            Plural::Two => "two",
            Plural::Few => "few",
            Plural::Many => "many",
            Plural::Other => "other",
        }
    }
}

/// One `operand [% m] (=|!=) ranges` of a rule.
struct Relation {
    operand: u8,
    modulo: Option<u64>,
    equal: bool,
    ranges: Vec<(u64, u64)>,
}

/// A rule: relations joined by `and`, those joined by `or`.
type Rule = Vec<Vec<Relation>>;

fn parse_rule(text: &str) -> Rule {
    text.split(" or ")
        .map(|and| {
            and.split(" and ")
                .filter_map(|rel| {
                    let (left, equal, right) = match rel.split_once("!=") {
                        Some((l, r)) => (l, false, r),
                        None => {
                            let (l, r) = rel.split_once('=')?;
                            (l, true, r)
                        }
                    };
                    let (operand, modulo) = match left.split_once('%') {
                        Some((o, m)) => (o.trim(), m.trim().parse().ok()),
                        None => (left.trim(), None),
                    };
                    let ranges = right
                        .split(',')
                        .filter_map(|r| {
                            let r = r.trim();
                            match r.split_once("..") {
                                Some((a, b)) => Some((a.parse().ok()?, b.parse().ok()?)),
                                None => r.parse().ok().map(|v| (v, v)),
                            }
                        })
                        .collect();
                    Some(Relation {
                        operand: *operand.as_bytes().first()?,
                        modulo,
                        equal,
                        ranges,
                    })
                })
                .collect()
        })
        .collect()
}

/// A number as plural rules see it: its integer digits, the fraction digits shown, and the compact exponent.
pub struct Operands<'a> {
    pub int: &'a str,
    pub frac: &'a str,
    pub exponent: i32,
}

/// An operand's value: integer digits (possibly too many for a `u64`), and whether a fraction follows them.
fn modulo(digits: &str, m: u64) -> u64 {
    digits.bytes().fold(0u64, |acc, b| (acc * 10 + u64::from(b - b'0')) % m)
}

impl Operands<'_> {
    fn holds(&self, r: &Relation) -> bool {
        let trimmed = self.frac.trim_end_matches('0');
        let small = |n: usize| n.to_string();
        let (digits, fraction): (String, bool) = match r.operand {
            b'n' => (self.int.to_string(), !trimmed.is_empty()),
            // ICU reads `i` as a 64-bit integer that keeps only the last 18 digits.
            b'i' => (self.int[self.int.len().saturating_sub(18)..].to_string(), false),
            b'v' => (small(self.frac.len()), false),
            b'w' => (small(trimmed.len()), false),
            b'f' => (self.frac.to_string(), false),
            b't' => (trimmed.to_string(), false),
            // A negative exponent is in no range.
            _ if self.exponent < 0 => return !r.equal,
            _ => (small(self.exponent as usize), false),
        };
        let digits = digits.trim_start_matches('0');
        let value = match r.modulo {
            Some(m) => Some(modulo(digits, m)),
            None if digits.len() > 18 => None,
            None => Some(digits.parse().unwrap_or(0)),
        };
        let hit = !fraction && value.is_some_and(|v| r.ranges.iter().any(|&(a, b)| (a..=b).contains(&v)));
        hit == r.equal
    }

    fn matches(&self, rule: &Rule) -> bool {
        rule.iter().any(|and| and.iter().all(|rel| self.holds(rel)))
    }
}

/// A locale's plural rules, in the order ICU tries them.
type Rules = Rc<Vec<(Plural, Rule)>>;

thread_local! {
    static RULES: RefCell<HashMap<&'static str, Rules>> = RefCell::new(HashMap::new());
    static LOCALES: RefCell<HashMap<&'static str, Rc<Locale>>> = RefCell::new(HashMap::new());
    static NUMBERED: RefCell<HashMap<(&'static str, &'static str), Rc<Locale>>> = RefCell::new(HashMap::new());
}

fn find<T: Copy>(table: &[(&str, T)], key: &str) -> Option<T> {
    table.binary_search_by(|(k, _)| (*k).cmp(key)).ok().map(|i| table[i].1)
}

/// The plural rules ICU applies for a locale: its own set or the one of the locale it falls back to.
fn rules_of(tag: &str) -> Rules {
    rules_in(data::PLURAL_LOCALES, tag)
}

/// The cardinal or ordinal rules of a locale.
fn rules_in(table: &[(&'static str, &'static str)], tag: &str) -> Rules {
    let mut key = tag;
    let set = loop {
        if let Some(set) = find(table, key) {
            break Some(set);
        }
        match key.rfind('-') {
            Some(i) => key = &key[..i],
            None => break None,
        }
    };
    let Some(set) = set else {
        return Rc::new(Vec::new());
    };
    RULES.with(|cache| {
        cache
            .borrow_mut()
            .entry(set)
            .or_insert_with(|| {
                let text = find(data::PLURAL_SETS, set).unwrap_or("");
                Rc::new(
                    text.split(';')
                        .filter_map(|entry| {
                            let (category, rule) = entry.split_once(':')?;
                            Some((Plural::named(category)?, parse_rule(rule)))
                        })
                        .collect(),
                )
            })
            .clone()
    })
}

/// The plural categories a locale has, `other` last.
fn categories(tag: &str) -> Vec<Plural> {
    let mut all: Vec<Plural> = rules_of(tag).iter().map(|(p, _)| *p).collect();
    all.push(Plural::Other);
    Plural::ALL.into_iter().filter(|p| all.contains(p)).collect()
}

/// The rules `Intl.PluralRules` selects with: cardinal or ordinal.
fn rules_for(tag: &str, ordinal: bool) -> Rules {
    if ordinal {
        rules_in(super::intl_plural_data::ORDINAL_LOCALES, tag)
    } else {
        rules_of(tag)
    }
}

/// The locale `Intl.PluralRules` resolves a request to: the longest of its locales the request starts with.
pub fn plural_locale(tag: &str) -> Option<&'static str> {
    static SET: OnceLock<HashSet<&'static str>> = OnceLock::new();
    let set = SET.get_or_init(|| super::intl_plural_data::AVAILABLE.split(' ').collect());
    let mut key = tag;
    loop {
        if let Some(found) = set.get(key) {
            return Some(found);
        }
        key = &key[..key.rfind('-')?];
    }
}

/// The category of a number for `Intl.PluralRules`.
pub fn plural_of(tag: &str, ordinal: bool, operands: &Operands) -> Plural {
    rules_for(tag, ordinal)
        .iter()
        .find(|(_, rule)| operands.matches(rule))
        .map_or(Plural::Other, |(p, _)| *p)
}

/// The categories as ICU lists them: in the order of its rules' keywords, `other` last.
pub fn plural_categories(tag: &str, ordinal: bool) -> Vec<&'static str> {
    let mut names: Vec<&'static str> = rules_for(tag, ordinal).iter().map(|(p, _)| p.name()).collect();
    names.sort_unstable();
    names.push("other");
    names
}

/// The category of a range, from the categories of its ends (CLDR plural ranges; `other` when none is given).
pub fn plural_range(tag: &str, start: Plural, end: Plural) -> Plural {
    use super::intl_plural_data as pd;
    let language = tag.split('-').next().unwrap_or(tag);
    let Some(set) = find(pd::RANGE_LOCALES, language) else {
        return Plural::Other;
    };
    let triples = find(pd::RANGE_SETS, set).unwrap_or("");
    triples
        .split(';')
        .find_map(|t| {
            let mut it = t.split(' ');
            let (a, b, r) = (it.next()?, it.next()?, it.next()?);
            (a == start.name() && b == end.name())
                .then(|| Plural::named(r))
                .flatten()
        })
        .unwrap_or(Plural::Other)
}

/// The category of a number in scientific notation, its operands those of the whole number: ICU tries the rules in
/// the order of its resource table, by name, so with an exponent French `many` (`e != 0..5`) is taken before `one`.
fn plural_scientific(tag: &str, operands: &Operands) -> Plural {
    let rules = rules_of(tag);
    let mut sorted: Vec<&(Plural, Rule)> = rules.iter().collect();
    sorted.sort_by_key(|(p, _)| p.name());
    sorted
        .into_iter()
        .find(|(_, rule)| operands.matches(rule))
        .map_or(Plural::Other, |(p, _)| *p)
}

pub fn plural(tag: &str, operands: &Operands) -> Plural {
    rules_of(tag)
        .iter()
        .find(|(_, rule)| operands.matches(rule))
        .map_or(Plural::Other, |(p, _)| *p)
}

// ---- locales ----------------------------------------------------------------------------------------------------

fn available() -> &'static HashSet<&'static str> {
    static SET: OnceLock<HashSet<&'static str>> = OnceLock::new();
    SET.get_or_init(|| data::AVAILABLE.split(' ').collect())
}

/// The locale a request resolves to, as V8's lookup does: the longest available tag the request starts with.
pub fn resolve(tag: &str) -> Option<&'static str> {
    let mut key = tag;
    loop {
        if let Some(found) = available().get(key) {
            return Some(found);
        }
        key = &key[..key.rfind('-')?];
    }
}

/// The locale whose data a locale inherits, for other services' data keyed the same way.
pub fn parent_tag(tag: &'static str) -> Option<&'static str> {
    parent(tag)
}

/// The digits of a numbering system, zero to nine; `None` for `latn` and for names that are not one.
pub fn digits_of(name: &str) -> Option<Vec<char>> {
    find(data::DIGITS, name).map(|d| d.chars().collect())
}

/// Whether a name is a numbering system Node writes with: `latn` or one of the decimal systems.
pub fn is_numbering_system(name: &str) -> bool {
    name == "latn" || find(data::DIGITS, name).is_some()
}

/// The locale whose data a locale inherits: `ll-Ssss-RR` → `ll-Ssss` when that is a locale, otherwise `ll`.
fn parent(tag: &'static str) -> Option<&'static str> {
    let mut parts = tag.split('-');
    let language = parts.next()?;
    let second = parts.next()?;
    let language_tag = &tag[..language.len()];
    if parts.next().is_some() {
        let script = &tag[..language.len() + 1 + second.len()];
        if available().contains(script) {
            return Some(script);
        }
    }
    Some(language_tag)
}

fn chain(tag: &'static str) -> Vec<&'static str> {
    let mut out = vec![tag];
    while let Some(p) = parent(out[out.len() - 1]) {
        out.push(p);
    }
    out
}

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

type Pair = [&'static str; 2];

fn pair(text: &'static str) -> Pair {
    let (a, b) = text.split_once('|').unwrap_or((text, text));
    [a, b]
}

/// `category=positive|negative;…`.
fn plural_pairs(text: &'static str) -> Vec<(Plural, Pair)> {
    text.split(';')
        .filter_map(|e| {
            let (c, p) = e.split_once('=')?;
            Some((Plural::named(c)?, pair(p)))
        })
        .collect()
}

/// A compacted magnitude: the power of ten removed and the pattern of each plural form.
pub struct Compact {
    magnitude: i32,
    shift: i32,
    exact_one: Option<&'static str>,
    forms: Vec<(Plural, &'static str)>,
}

fn compact_forms(text: &'static str) -> Vec<Compact> {
    text.split('|')
        .filter(|e| !e.is_empty())
        .filter_map(|entry| {
            let mut fields = entry.splitn(3, ',');
            let magnitude = fields.next()?.parse().ok()?;
            let shift = fields.next()?.parse().ok()?;
            let mut c = Compact {
                magnitude,
                shift,
                exact_one: None,
                forms: Vec::new(),
            };
            for form in fields.next()?.split(';') {
                let (category, pattern) = form.split_once('=')?;
                match category {
                    "" => {}
                    // `=1=…`: split at the first `=` leaves `""` and `1=…`.
                    _ => match Plural::named(category) {
                        Some(p) => c.forms.push((p, pattern)),
                        None => return None,
                    },
                }
                if category.is_empty() {
                    c.exact_one = pattern.strip_prefix("1=");
                }
            }
            Some(c)
        })
        .collect()
}

/// A locale's compact currency forms (`intl_notation_data`), each sample's plural form found by the locale's
/// own rules with the magnitude removed as the exponent, as ICU selects them.
fn currency_compact_forms(tag: &'static str, own: Option<&'static str>) -> Vec<Compact> {
    use super::intl_notation_data::{CURRENCY_COMPACT, SAMPLES};
    let Some(text) = own.or_else(|| chain(tag).into_iter().find_map(|t| find(&CURRENCY_COMPACT, t))) else {
        return Vec::new();
    };
    text.split('|')
        .filter_map(|entry| {
            let mut fields = entry.splitn(3, ',');
            let magnitude: i32 = fields.next()?.parse().ok()?;
            let shift: i32 = fields.next()?.parse().ok()?;
            // The pattern of each sample.
            let mut by_sample: [&'static str; 15] = [""; 15];
            for group in fields.next()?.split(';') {
                let (samples, pattern) = group.split_once(':')?;
                for (i, slot) in by_sample.iter_mut().enumerate() {
                    if samples == "*" || samples.contains(char::from_digit(i as u32, 16)?) {
                        *slot = pattern;
                    }
                }
            }
            let up = magnitude - shift;
            let mut c = Compact {
                magnitude,
                shift,
                exact_one: (up == 0).then_some(by_sample[0]),
                forms: Vec::new(),
            };
            // The samples as the compacted number shows them: `1.5` a magnitude up is `15`.
            for (i, sample) in SAMPLES
                .iter()
                .enumerate()
                .skip(1)
                .chain(std::iter::once((0, &SAMPLES[0])))
            {
                let (int, frac) = sample.split_once('.').unwrap_or((sample, ""));
                let mut digits = format!("{int}{frac}");
                let point = int.len() as i32 + up;
                while (digits.len() as i32) < point {
                    digits.push('0');
                }
                let (int, frac) = digits.split_at(point as usize);
                let p = plural(
                    tag,
                    &Operands {
                        int,
                        frac,
                        exponent: shift,
                    },
                );
                if !c.forms.iter().any(|f| f.0 == p) && !by_sample[i].is_empty() {
                    c.forms.push((p, by_sample[i]));
                }
            }
            Some(c)
        })
        .collect()
}

pub struct Locale {
    pub tag: &'static str,
    pub numbering: &'static str,
    digits: Option<Vec<char>>,
    /// Decimal, group, minus, plus, percent, NaN, infinity.
    sym: [&'static str; 7],
    /// The marks before and after a plus sign, when they are not the minus sign's (`\u{200f}+` next to `\u{61c}-`).
    plus_marks: Option<(&'static str, &'static str)>,
    /// The exponent separator of scientific notation: `E`, `×10^`.
    exponent: &'static str,
    /// Primary and secondary grouping of decimal, percent, currency, alphabetic currency, accounting and
    /// alphabetic accounting numbers.
    grouping: [(usize, usize); 6],
    min_grouping: usize,
    /// Decimal, percent, currency, alphabetic currency, accounting, alphabetic accounting.
    patterns: [Pair; 6],
    /// Decimal and group separators of currency amounts.
    currency_sep: Pair,
    names: Vec<(Plural, Pair)>,
    /// Short and long compact forms.
    compact: [Vec<Compact>; 2],
    /// Compact currency forms, read when first needed: `¤# [k]`, `~` and its own negative after it.
    currency_compact: OnceCell<Vec<Compact>>,
    /// The compact currency forms of a numbering system that has its own, in place of the locale's.
    currency_compact_text: Option<&'static str>,
}

impl Locale {
    fn exponent_symbol(&self) -> &'static str {
        self.exponent
    }

    /// The sign of an approximate number: `~`, `≈`, `約`.
    fn approximately_symbol(&self) -> &'static str {
        chain(self.tag)
            .into_iter()
            .find_map(|t| find(&super::intl_notation_data::APPROXIMATELY, t))
            .unwrap_or("~")
    }

    /// The text between the ends of a range: `–`, `～`, ` – `.
    fn range_symbol(&self) -> &'static str {
        chain(self.tag)
            .into_iter()
            .find_map(|t| find(&super::intl_notation_data::RANGE, t))
            .unwrap_or("–")
    }

    fn currency_compact(&self) -> &[Compact] {
        self.currency_compact
            .get_or_init(|| currency_compact_forms(self.tag, self.currency_compact_text))
    }

    /// The minus sign as the decimal pattern writes it, with its marks: `-`, `\u{61c}-`, `\u{200e}-\u{200e}`.
    fn minus_with_marks(&self) -> String {
        let negative = self.patterns[0][1];
        let prefix = &negative[..negative.find('#').unwrap_or(0)];
        match prefix.split_once('-') {
            Some((before, after)) => {
                let marks = |t: &str| t.chars().all(|c| matches!(c, '\u{200e}' | '\u{200f}' | '\u{61c}'));
                let before = &before[before.trim_end_matches(['\u{200e}', '\u{200f}', '\u{61c}']).len()..];
                let after = if marks(after) { after } else { "" };
                format!("{before}-{after}")
            }
            None => "-".into(),
        }
    }

    pub fn decimal_symbol(&self) -> &'static str {
        self.sym[0]
    }

    /// What a negative integer is written with before its digits: the decimal pattern's negative prefix with the
    /// minus sign in it (`\u{200e}−` in Persian).
    pub fn minus_prefix(&self) -> String {
        let negative = self.patterns[0][1];
        let prefix = &negative[..negative.find('#').unwrap_or(0)];
        prefix.replace('-', self.sym[2])
    }
}

pub fn locale(tag: &'static str) -> Rc<Locale> {
    if let Some(l) = LOCALES.with(|c| c.borrow().get(tag).cloned()) {
        return l;
    }
    let l = Rc::new(build(tag, field_of(tag, 0), |i| field_of(tag, i)));
    LOCALES.with(|c| c.borrow_mut().insert(tag, l.clone()));
    l
}

/// A locale written with a numbering system: its own when `numbering` is the locale's or is not one Node writes
/// with (`latn` or a decimal system), otherwise that system's symbols and patterns as ICU finds them.
pub fn locale_in(tag: &'static str, numbering: &str) -> Rc<Locale> {
    let own = locale(tag);
    let Some(nu) = numbering_name(numbering).filter(|nu| *nu != own.numbering) else {
        return own;
    };
    if let Some(l) = NUMBERED.with(|c| c.borrow().get(&(tag, nu)).cloned()) {
        return l;
    }
    let l = Rc::new(build(tag, nu, |i| match i {
        1..=10 | EXPONENT_FIELD => numbered_field(tag, nu, i),
        // A numbering system's own compact forms are rare (`lo` with `laoo`): stored on the chain or the locale's.
        _ => chain(tag)
            .into_iter()
            .find_map(|t| stored_field(t, nu, i))
            .unwrap_or_else(|| field_of(tag, i)),
    }));
    NUMBERED.with(|c| c.borrow_mut().insert((tag, nu), l.clone()));
    l
}

/// A numbering system Node writes with, by its own name: `latn` or one of the decimal systems.
fn numbering_name(name: &str) -> Option<&'static str> {
    if name == "latn" {
        return Some("latn");
    }
    let i = data::DIGITS.binary_search_by(|(k, _)| (*k).cmp(name)).ok()?;
    Some(data::DIGITS[i].0)
}

/// Where the exponent separator is in a numbering system's record; a locale's own is in `intl_notation_data`.
const EXPONENT_FIELD: usize = 13;
/// Where a numbering system's own compact currency forms are; a locale's own are in `intl_notation_data`.
const CURRENCY_COMPACT_FIELD: usize = 14;

/// Field `i` of a locale's own record, inherited along its chain.
fn field_of(tag: &'static str, i: usize) -> &'static str {
    if i == EXPONENT_FIELD {
        return chain(tag)
            .into_iter()
            .find_map(|t| find(&super::intl_notation_data::EXPONENT, t))
            .unwrap_or("E");
    }
    chain(tag)
        .iter()
        .filter_map(|t| records().get(t))
        .find_map(|f| f.get(i).copied().filter(|v| !v.is_empty()))
        .unwrap_or("")
}

fn numbered_records() -> &'static HashMap<&'static str, Vec<&'static str>> {
    static MAP: OnceLock<HashMap<&'static str, Vec<&'static str>>> = OnceLock::new();
    MAP.get_or_init(|| {
        super::intl_numbering_data::NUMBERING_LOCALES
            .lines()
            .filter_map(|line| {
                let mut fields = line.split('\t');
                // The numbering system field is not stored: field 1 is the first after the key.
                let key = fields.next()?;
                Some((key, std::iter::once("").chain(fields).collect()))
            })
            .collect()
    })
}

/// Field `i` stored for `tag` written with the numbering system `nu`.
fn stored_field(tag: &str, nu: &str, i: usize) -> Option<&'static str> {
    numbered_records()
        .get(format!("{tag}@{nu}").as_str())
        .and_then(|f| f.get(i).copied())
        .filter(|v| !v.is_empty())
}

/// Field `i` of a locale written with the numbering system `nu`, found as `intl_numbering_data` describes.
fn numbered_field(tag: &'static str, nu: &'static str, i: usize) -> &'static str {
    let stored = |t: &str| stored_field(t, nu, i);
    for t in chain(tag) {
        if let Some(v) = stored(t) {
            return v;
        }
        if field_of(t, 0) == nu {
            return field_of(t, i);
        }
    }
    if let Some(v) = stored("") {
        return v;
    }
    if nu != "latn" {
        return numbered_field(tag, "latn", i);
    }
    field_of(tag, i)
}

/// A locale from the fields of its record.
fn build(tag: &'static str, numbering: &'static str, field: impl Fn(usize) -> &'static str) -> Locale {
    let digits = find(data::DIGITS, numbering).map(|d| d.chars().collect());
    let mut sym = [""; 7];
    let mut symbols = field(1).split('|');
    for (slot, value) in sym.iter_mut().zip(symbols.by_ref()) {
        *slot = value;
    }
    let plus_marks = symbols.next().map(|before| (before, symbols.next().unwrap_or("")));
    let mut grouping = [(0, 0); 6];
    let mut min_grouping = 1;
    for (i, g) in field(2).split('|').enumerate() {
        match g.split_once(',') {
            Some((a, b)) if i < 6 => grouping[i] = (a.parse().unwrap_or(0), b.parse().unwrap_or(0)),
            _ => min_grouping = g.parse().unwrap_or(1),
        }
    }
    Locale {
        tag,
        numbering,
        plus_marks,
        exponent: field(EXPONENT_FIELD),
        digits,
        sym,
        grouping,
        min_grouping,
        patterns: [
            pair(field(3)),
            pair(field(4)),
            pair(field(5)),
            pair(field(6)),
            pair(field(7)),
            pair(field(8)),
        ],
        currency_sep: pair(field(9)),
        names: plural_pairs(field(10)),
        compact: [compact_forms(field(11)), compact_forms(field(12))],
        currency_compact: OnceCell::new(),
        currency_compact_text: Some(field(CURRENCY_COMPACT_FIELD)).filter(|t| !t.is_empty()),
    }
}

// ---- currencies -------------------------------------------------------------------------------------------------

fn currency_blocks() -> &'static HashMap<&'static str, &'static str> {
    static MAP: OnceLock<HashMap<&'static str, &'static str>> = OnceLock::new();
    MAP.get_or_init(|| {
        let text = data::CURRENCY_TEXT;
        let mut map = HashMap::new();
        let mut rest = text;
        while let Some(at) = rest.strip_prefix('@') {
            let (tag, body) = at.split_once('\n').unwrap_or((at, ""));
            let end = body.find("\n@").map_or(body.len(), |i| i + 1);
            map.insert(tag, &body[..end]);
            rest = &body[end..];
        }
        map
    })
}

fn currency_line(block: &'static str, code: &str) -> Option<Vec<&'static str>> {
    block
        .lines()
        .find(|l| {
            l.strip_prefix(code)
                .is_some_and(|r| r.is_empty() || r.starts_with('\t'))
        })
        .map(|l| l.split('\t').skip(1).collect())
}

pub fn is_known_currency(code: &str) -> bool {
    data::CURRENCIES.split(' ').any(|c| c == code)
}

pub fn currency_digits(code: &str) -> usize {
    find(data::CURRENCY_DIGITS, code).map_or(2, usize::from)
}

/// How one currency is written in one locale.
pub struct Currency {
    pub code: String,
    pub symbol: String,
    pub narrow: String,
    /// One name per plural category of the locale; `None` when the code has no stored names.
    names: Option<Vec<(Plural, &'static str)>>,
    sep: Option<Pair>,
    patterns: Vec<(&'static str, Pair)>,
    name_patterns: Option<Vec<(Plural, Pair)>>,
}

/// The first non-empty value of field `i` for `code`, walking the locale's chain and then the default block, with
/// the tag of the block it came from.
fn currency_field(tags: &[&'static str], code: &str, i: usize) -> Option<(&'static str, &'static str)> {
    tags.iter().chain(std::iter::once(&"")).find_map(|t| {
        let block = currency_blocks().get(t)?;
        let fields = currency_line(block, code)?;
        fields.get(i).copied().filter(|v| !v.is_empty()).map(|v| (*t, v))
    })
}

pub fn currency(tag: &'static str, code: &str) -> Currency {
    let code = code.to_string();
    if !is_known_currency(&code) {
        return Currency {
            symbol: code.clone(),
            narrow: code.clone(),
            names: None,
            sep: None,
            patterns: Vec::new(),
            name_patterns: None,
            code,
        };
    }
    let tags = chain(tag);
    let symbol = currency_field(&tags, &code, 0).map_or(code.clone(), |(_, v)| v.to_string());
    // A narrow symbol no locale names is the default symbol, not the locale's own.
    let default_symbol = currency_field(&[], &code, 0).map_or(code.as_str(), |(_, v)| v);
    let narrow = currency_field(&tags, &code, 1).map_or(default_symbol.to_string(), |(_, v)| v.to_string());
    let current = data::CURRENT_CURRENCIES.split(' ').any(|c| c == code);
    let names = current.then(|| {
        let own = categories(tag);
        match currency_field(&tags, &code, 2) {
            // The names are one per category of the locale that stored them.
            Some((from, text)) => {
                let theirs = categories(from);
                let mut forms: Vec<(Plural, &'static str)> = Vec::new();
                let mut last = "";
                for (p, f) in theirs.iter().zip(text.split('|')) {
                    if !f.is_empty() {
                        last = f;
                    }
                    forms.push((*p, last));
                }
                let other = forms.iter().find(|(p, _)| *p == Plural::Other).map_or("", |f| f.1);
                own.iter()
                    .map(|p| (*p, forms.iter().find(|(q, _)| q == p).map_or(other, |f| f.1)))
                    .collect()
            }
            None => Vec::new(),
        }
    });
    let special = |i: usize| currency_field(&tags, &code, i).map(|(_, v)| v).filter(|v| *v != "-");
    Currency {
        names,
        sep: special(3).map(pair),
        patterns: special(4)
            .map(|t| {
                t.split(';')
                    .filter_map(|e| e.split_once('=').map(|(k, p)| (k, pair(p))))
                    .collect()
            })
            .unwrap_or_default(),
        name_patterns: special(5).map(plural_pairs),
        symbol,
        narrow,
        code,
    }
}

// ---- decimal numbers --------------------------------------------------------------------------------------------

/// A finite number in decimal: `0.d1d2… × 10^point`, the digits without leading or trailing zeros.
#[derive(Clone, Debug, PartialEq)]
pub struct Dec {
    pub negative: bool,
    pub digits: Vec<u8>,
    pub point: i32,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Num {
    NaN,
    Infinite(bool),
    Finite(Dec),
}

impl Dec {
    fn trim(mut self) -> Dec {
        let lead = self.digits.iter().take_while(|d| **d == 0).count();
        self.digits.drain(..lead);
        self.point -= lead as i32;
        while self.digits.last() == Some(&0) {
            self.digits.pop();
        }
        if self.digits.is_empty() {
            self.point = 0;
        }
        self
    }

    pub fn is_zero(&self) -> bool {
        self.digits.is_empty()
    }

    /// The power of ten of the first digit.
    fn magnitude(&self) -> i32 {
        self.point - 1
    }

    /// Round with `mode` so that no digit below `10^mag` remains.
    fn round_to(&mut self, mag: i32, mode: RoundingMode) {
        let keep = self.point - mag;
        if self.is_zero() || keep >= self.digits.len() as i32 {
            return;
        }
        // What is dropped, against half a unit of the last digit kept.
        let (keep, half) = if keep < 0 {
            (0, std::cmp::Ordering::Less)
        } else {
            let k = keep as usize;
            let first = self.digits[k];
            let rest = self.digits[k + 1..].iter().any(|d| *d != 0);
            (k, (first, rest).cmp(&(5, false)))
        };
        let odd = keep > 0 && self.digits[keep - 1] % 2 == 1;
        let up = mode.rounds_up(self.negative, half, odd);
        self.digits.truncate(keep);
        if keep == 0 {
            // Every digit is dropped: the result is zero or one unit of `10^mag`.
            self.digits.clear();
            if up {
                self.digits.push(1);
                self.point = mag + 1;
            } else {
                self.point = 0;
            }
            return;
        }
        if up {
            self.increment_last();
        }
        let d = std::mem::take(&mut self.digits);
        let negative = self.negative;
        *self = Dec {
            negative,
            digits: d,
            point: self.point,
        }
        .trim();
    }

    /// Adds one unit of the last digit.
    fn increment_last(&mut self) {
        let mut i = self.digits.len();
        loop {
            if i == 0 {
                self.digits.insert(0, 1);
                self.point += 1;
                break;
            }
            i -= 1;
            if self.digits[i] == 9 {
                self.digits[i] = 0;
            } else {
                self.digits[i] += 1;
                break;
            }
        }
    }

    /// Round to a multiple of `increment × 10^mag` with `mode` (ICU's `Precision::incrementExact`).
    fn round_to_increment(&mut self, increment: u32, mag: i32, mode: RoundingMode) {
        if increment <= 1 {
            return self.round_to(mag, mode);
        }
        if self.is_zero() {
            return;
        }
        // The integer part in units of `10^mag`, and whether anything is left below it.
        let units_len = (self.point - mag).max(0) as usize;
        let digit = |i: usize| self.digits.get(i).copied().unwrap_or(0);
        let units: Vec<u8> = (0..units_len).map(digit).collect();
        let below: Vec<u8> = self.digits.get(units_len..).map(|d| d.to_vec()).unwrap_or_default();
        let rem = units
            .iter()
            .fold(0u64, |acc, d| (acc * 10 + u64::from(*d)) % u64::from(increment));
        let fraction = below.iter().any(|d| *d != 0);
        if rem == 0 && !fraction {
            return;
        }
        // (rem + fraction) against increment / 2.
        let twice = 2 * rem as i64;
        let gap = i64::from(increment) - twice;
        let half_frac = (
            below.first().copied().unwrap_or(0),
            below.iter().skip(1).any(|d| *d != 0),
        )
            .cmp(&(5, false));
        let half = match gap {
            g if g <= 0 => std::cmp::Ordering::Greater,
            1 if !fraction => std::cmp::Ordering::Less,
            1 => half_frac,
            _ => std::cmp::Ordering::Less,
        };
        let half = if gap == 0 && !fraction {
            std::cmp::Ordering::Equal
        } else {
            half
        };
        // The multiple below: units − rem; even when that multiple's count of increments is even.
        let mut lower = units.clone();
        sub_small(&mut lower, rem);
        let count_odd = {
            let q = div_small(&lower, u64::from(increment));
            q.last().is_some_and(|d| d % 2 == 1)
        };
        let up = mode.rounds_up(self.negative, half, count_odd);
        if up {
            add_small(&mut lower, u64::from(increment));
        }
        let point = lower.len() as i32 + mag;
        let negative = self.negative;
        *self = Dec {
            negative,
            digits: lower,
            point,
        }
        .trim();
    }

    /// Integer digits (at least `min_int`) and fraction digits (at least `min_frac`).
    fn text(&self, min_int: usize, min_frac: usize) -> (String, String) {
        let digit = |i: i32| -> char {
            if i < 0 || i as usize >= self.digits.len() {
                '0'
            } else {
                (b'0' + self.digits[i as usize]) as char
            }
        };
        let int_len = self.point.max(0) as usize;
        let mut int: String = (0..int_len as i32).map(digit).collect();
        if int.len() < min_int {
            int = "0".repeat(min_int - int.len()) + &int;
        }
        let frac_len = ((self.digits.len() as i32 - self.point).max(0) as usize).max(min_frac);
        let frac: String = (0..frac_len as i32).map(|k| digit(self.point + k)).collect();
        (int, frac)
    }
}

/// Subtracts a small number from decimal digits (most significant first) that are at least that large.
fn sub_small(digits: &mut [u8], mut n: u64) {
    let mut borrow = 0i64;
    for d in digits.iter_mut().rev() {
        let take = (n % 10) as i64 + borrow;
        n /= 10;
        let mut v = i64::from(*d) - take;
        borrow = 0;
        if v < 0 {
            v += 10;
            borrow = 1;
        }
        *d = v as u8;
    }
}

/// Adds a small number to decimal digits, growing them on a carry.
fn add_small(digits: &mut Vec<u8>, mut n: u64) {
    let mut i = digits.len();
    while n > 0 {
        let v = n % 10 + if i > 0 { u64::from(digits[i - 1]) } else { 0 };
        n /= 10;
        if i == 0 {
            digits.insert(0, (v % 10) as u8);
        } else {
            digits[i - 1] = (v % 10) as u8;
            i -= 1;
        }
        n += v / 10;
    }
}

/// Decimal digits divided by a small number, the remainder dropped.
fn div_small(digits: &[u8], n: u64) -> Vec<u8> {
    let mut rem = 0u64;
    digits
        .iter()
        .map(|d| {
            let v = rem * 10 + u64::from(*d);
            rem = v % n;
            (v / n) as u8
        })
        .collect()
}

/// `roundingMode`, as ICU rounds with it.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum RoundingMode {
    Ceil,
    Floor,
    Expand,
    Trunc,
    HalfCeil,
    HalfFloor,
    HalfExpand,
    HalfTrunc,
    HalfEven,
}

impl RoundingMode {
    pub const NAMES: [&'static str; 9] = [
        "ceil",
        "floor",
        "expand",
        "trunc",
        "halfCeil",
        "halfFloor",
        "halfExpand",
        "halfTrunc",
        "halfEven",
    ];
    const ALL: [RoundingMode; 9] = [
        RoundingMode::Ceil,
        RoundingMode::Floor,
        RoundingMode::Expand,
        RoundingMode::Trunc,
        RoundingMode::HalfCeil,
        RoundingMode::HalfFloor,
        RoundingMode::HalfExpand,
        RoundingMode::HalfTrunc,
        RoundingMode::HalfEven,
    ];

    pub fn named(name: &str) -> Option<RoundingMode> {
        Self::NAMES.iter().position(|n| *n == name).map(|i| Self::ALL[i])
    }

    pub fn name(self) -> &'static str {
        Self::NAMES[Self::ALL.iter().position(|m| *m == self).unwrap_or(6)]
    }

    /// Whether a magnitude moves away from zero, given the sign, what is dropped against half a unit (never
    /// `Less` with nothing dropped: the caller does not round then) and whether the kept last unit is odd.
    fn rounds_up(self, negative: bool, half: std::cmp::Ordering, odd: bool) -> bool {
        use std::cmp::Ordering::*;
        let toward_positive = !negative;
        match self {
            RoundingMode::Ceil => toward_positive,
            RoundingMode::Floor => !toward_positive,
            RoundingMode::Expand => true,
            RoundingMode::Trunc => false,
            _ if half == Greater => true,
            _ if half == Less => false,
            RoundingMode::HalfCeil => toward_positive,
            RoundingMode::HalfFloor => !toward_positive,
            RoundingMode::HalfExpand => true,
            RoundingMode::HalfTrunc => false,
            RoundingMode::HalfEven => odd,
        }
    }
}

impl Num {
    pub fn from_f64(x: f64) -> Num {
        if x.is_nan() {
            return Num::NaN;
        }
        if x.is_infinite() {
            return Num::Infinite(x < 0.0);
        }
        let text = format!("{:e}", x.abs());
        let (mantissa, exp) = text.split_once('e').unwrap_or((&text, "0"));
        let exp: i32 = exp.parse().unwrap_or(0);
        let digits: Vec<u8> = mantissa.bytes().filter(u8::is_ascii_digit).map(|b| b - b'0').collect();
        Num::Finite(
            Dec {
                negative: x.is_sign_negative(),
                digits,
                point: exp + 1,
            }
            .trim(),
        )
    }

    /// A string read as an exact decimal (`StringNumericLiteral`), or `None` when it is not a decimal literal.
    pub fn from_decimal_text(text: &str) -> Option<Num> {
        let t = text.trim_matches(|c: char| c.is_whitespace() || c == '\u{feff}');
        if t.is_empty() {
            return Some(Num::Finite(Dec {
                negative: false,
                digits: vec![],
                point: 0,
            }));
        }
        let (negative, body) = match t.as_bytes()[0] {
            b'-' => (true, &t[1..]),
            b'+' => (false, &t[1..]),
            _ => (false, t),
        };
        if body == "Infinity" {
            return Some(Num::Infinite(negative));
        }
        let (mantissa, exp) = match body.find(['e', 'E']) {
            Some(i) => (&body[..i], Some(&body[i + 1..])),
            None => (body, None),
        };
        let exp: i32 = match exp {
            Some(e) => {
                let digits = e.trim_start_matches(['+', '-']);
                if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) || e.len() - digits.len() > 1 {
                    return None;
                }
                e.parse().ok().filter(|v: &i32| v.abs() <= 100_000)?
            }
            None => 0,
        };
        let (int, frac) = mantissa.split_once('.').unwrap_or((mantissa, ""));
        if (int.is_empty() && frac.is_empty())
            || !int.bytes().all(|b| b.is_ascii_digit())
            || !frac.bytes().all(|b| b.is_ascii_digit())
        {
            return None;
        }
        let digits: Vec<u8> = int.bytes().chain(frac.bytes()).map(|b| b - b'0').collect();
        Some(Num::Finite(
            Dec {
                negative,
                digits,
                point: int.len() as i32 + exp,
            }
            .trim(),
        ))
    }
}

// ---- options ----------------------------------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Style {
    Decimal,
    Percent,
    Currency,
    Unit,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Display {
    Symbol,
    Narrow,
    Code,
    Name,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum RoundingType {
    Fraction,
    Significant,
    MorePrecision,
    LessPrecision,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Grouping {
    Off,
    Auto,
    Always,
    Min2,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Notation {
    Standard,
    Short,
    Long,
    Scientific,
    Engineering,
}

impl Notation {
    /// Short or long compact notation.
    pub fn compact(self) -> bool {
        matches!(self, Notation::Short | Notation::Long)
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum SignDisplay {
    Auto,
    Never,
    Always,
    ExceptZero,
    Negative,
}

/// Everything a format needs, resolved from the options.
#[derive(Clone, Debug)]
pub struct Format {
    pub style: Style,
    pub currency: Option<String>,
    pub display: Display,
    pub accounting: bool,
    pub min_int: usize,
    pub min_frac: usize,
    pub max_frac: usize,
    pub min_sig: usize,
    pub max_sig: usize,
    pub rounding: RoundingType,
    pub mode: RoundingMode,
    /// `roundingIncrement`: 1, or a multiple of `10^-max_frac` to round to.
    pub increment: u32,
    pub strip_if_integer: bool,
    pub grouping: Grouping,
    pub notation: Notation,
    pub sign: SignDisplay,
    /// The unit of `style: "unit"` (`kilometer-per-hour`) and how it is written.
    pub unit: Option<String>,
    pub unit_width: super::intl_unit::Width,
}

#[derive(Clone)]
pub struct Part {
    pub kind: &'static str,
    pub text: String,
}

/// What this formatter cannot write as ICU does.
pub type Unsupported = &'static str;

impl Format {
    /// Rounds as ICU does and returns the fraction digits that must show.
    fn round(&self, d: &mut Dec) -> usize {
        let frac_round = -(self.max_frac as i32);
        let frac_show = if self.min_frac == 0 {
            i32::MAX
        } else {
            -(self.min_frac as i32)
        };
        let mag = |d: &Dec| if d.is_zero() { 0 } else { d.magnitude() };
        let shown = match self.rounding {
            RoundingType::Fraction if self.increment > 1 => {
                d.round_to_increment(self.increment, frac_round, self.mode);
                frac_show
            }
            RoundingType::Fraction => {
                d.round_to(frac_round, self.mode);
                frac_show
            }
            RoundingType::Significant => {
                d.round_to(mag(d) - self.max_sig as i32 + 1, self.mode);
                mag(d) - self.min_sig as i32 + 1
            }
            RoundingType::MorePrecision | RoundingType::LessPrecision => {
                let more = self.rounding == RoundingType::MorePrecision;
                let mut sig_round = mag(d) - self.max_sig as i32 + 1;
                let round = if more {
                    frac_round.min(sig_round)
                } else {
                    frac_round.max(sig_round)
                };
                if !d.is_zero() {
                    let upper = d.magnitude();
                    d.round_to(round, self.mode);
                    if !d.is_zero() && d.magnitude() != upper && frac_round == sig_round {
                        sig_round += 1;
                    }
                }
                let sig_show = mag(d) - self.min_sig as i32 + 1;
                match (more, sig_round <= frac_round) {
                    (true, true) | (false, false) => sig_show,
                    _ => frac_show,
                }
            }
        };
        let mut min_frac = (-(shown.min(0) as i64)).max(0) as usize;
        if shown == i32::MAX {
            min_frac = 0;
        }
        if self.strip_if_integer && d.digits.len() as i32 <= d.point {
            min_frac = 0;
        }
        min_frac
    }

    /// The integer and fraction digits a finite number is written with, as plural rules read them; `None` for NaN
    /// and the infinities.
    pub fn digits(&self, x: &Num) -> Option<(String, String)> {
        let Num::Finite(d) = x else {
            return None;
        };
        let mut d = d.clone();
        let min_frac = self.round(&mut d);
        Some(d.text(self.min_int, min_frac))
    }

    pub fn format(&self, loc: &Locale, x: &Num) -> Result<Formatted, Unsupported> {
        let mut f = self.format_with(loc, x, false, None)?;
        f.parts = join_names(std::mem::take(&mut f.parts));
        Ok(f)
    }

    /// A range, as ICU's NumberRangeFormatter writes it for V8 (collapse `auto`, identity fallback
    /// `approximately`): each part with the end it comes from, `startRange`, `endRange` or `shared`.
    pub fn format_range(&self, loc: &Locale, a: &Num, b: &Num) -> Result<Vec<(Part, &'static str)>, Unsupported> {
        // A unit pattern with no number (`متر`, one meter) is not the range's: the number is written as `other`
        // would write it, and the range's own form goes around both.
        let side = |x: &Num| -> Result<Formatted, Unsupported> {
            let f = self.format_with(loc, x, false, None)?;
            if f.core.0 < f.core.1 {
                return Ok(f);
            }
            let mut g = self.format_with(loc, x, false, Some(Plural::Other))?;
            g.form = f.form;
            Ok(g)
        };
        let first = side(a)?;
        let second = side(b)?;
        if first.misplaced.is_some() || second.misplaced.is_some() {
            return Err("a range of currency names ICU writes with a misplaced digit");
        }
        if first.core.0 == first.core.1 || second.core.0 == second.core.1 {
            return Err("a range of a unit whose pattern has no number");
        }
        let same = |x: &[Part], y: &[Part]| {
            x.len() == y.len() && x.iter().zip(y).all(|(p, q)| p.kind == q.kind && p.text == q.text)
        };
        let points = |x: &[Part]| x.iter().map(|p| p.text.chars().count()).sum::<usize>();
        let (p1, p2) = (first.pieces(), second.pieces());
        let inner =
            |c: &[Part]| -> Vec<Part> { c.iter().filter(|p| p.kind.starts_with("exponent")).cloned().collect() };
        // The affixes as ICU compares them, before it puts its currency spacing in.
        let unspaced = |x: &[Part], spaced: bool, at_end: bool| -> Vec<Part> {
            let mut v = x.to_vec();
            let edge = if at_end { v.last_mut() } else { v.first_mut() };
            if let Some(p) = edge.filter(|p| spaced && p.kind == "literal") {
                if at_end {
                    p.text.pop();
                } else {
                    p.text.remove(0);
                }
            }
            v.retain(|p| !p.text.is_empty());
            v
        };
        let middle_same = same(
            &unspaced(p1.1, first.spaced.0, true),
            &unspaced(p2.1, second.spaced.0, true),
        ) && same(
            &unspaced(p1.3, first.spaced.1, false),
            &unspaced(p2.3, second.spaced.1, false),
        );
        // Equal after rounding, with every affix equal: one number, approximately.
        if middle_same && same(p1.0, p2.0) && same(p1.4, p2.4) && same(p1.2, p2.2) {
            let parts = join_names(self.format_with(loc, a, true, None)?.parts);
            return Ok(parts.into_iter().map(|p| (p, "shared")).collect());
        }
        // The unit or currency name is always written once, in the form the range takes; the affixes of the pattern
        // once only when equal and more than one character; the exponent never.
        let collapse_middle = middle_same && points(p1.1) + points(p1.3) > 1;
        let repeat = !inner(p1.2).is_empty() || (!collapse_middle && points(p1.1) + points(p1.3) > 0);
        let mut separator = loc.range_symbol().to_string();
        if repeat {
            // ICU's pattern white space, which a thin space is not.
            let white = |c: char| {
                matches!(
                    c,
                    '\t'..='\r' | ' ' | '\u{85}' | '\u{200e}' | '\u{200f}' | '\u{2028}' | '\u{2029}'
                )
            };
            if !separator.starts_with(white) {
                separator.insert(0, ' ');
            }
            if !separator.ends_with(white) {
                separator.push(' ');
            }
        }
        let outer_of = |f: &Formatted| -> (Vec<Part>, Vec<Part>) {
            let p = f.pieces();
            (p.0.to_vec(), p.4.to_vec())
        };
        let (outer_before, outer_after) = match (first.form, second.form) {
            (Some(x), Some(y)) => {
                let form = plural_range(loc.tag, x, y);
                if form == y {
                    outer_of(&second)
                } else if form == x {
                    outer_of(&first)
                } else {
                    outer_of(&self.format_with(loc, b, false, Some(form))?)
                }
            }
            _ => outer_of(&second),
        };
        // The parts, and where each end's span is in characters: V8 takes a part's source from the span it lies
        // wholly in. ICU puts its currency spacing into affixes written once after it has measured the spans, so
        // a space it puts before the first number moves the text but not the spans (`USD 3.00–5.00`).
        let mut out: Vec<Part> = Vec::new();
        let mut spans = [(0usize, 0usize); 2];
        let length = |out: &[Part]| out.iter().map(|p| p.text.chars().count()).sum::<usize>();
        let separator = Part {
            kind: "literal",
            text: separator,
        };
        out.extend_from_slice(&outer_before);
        if collapse_middle {
            out.extend_from_slice(p1.1);
            let shift = usize::from(first.spaced.0);
            spans[0].0 = length(&out) - shift;
            out.extend_from_slice(p1.2);
            spans[0].1 = length(&out) - shift;
            out.push(separator);
            spans[1].0 = length(&out) - shift;
            out.extend_from_slice(p2.2);
            spans[1].1 = length(&out) - shift;
            out.extend_from_slice(p2.3);
        } else {
            spans[0].0 = length(&out);
            out.extend_from_slice(&[p1.1, p1.2, p1.3].concat());
            spans[0].1 = length(&out);
            out.push(separator);
            spans[1].0 = length(&out);
            out.extend_from_slice(&[p2.1, p2.2, p2.3].concat());
            spans[1].1 = length(&out);
        }
        out.extend_from_slice(&outer_after);
        let mut merged: Vec<Part> = Vec::new();
        for p in out {
            match merged.last_mut() {
                // Literal text next to literal text is one part, and a symbol next to the name it was split from.
                Some(last) if last.kind == p.kind && matches!(p.kind, "literal" | "currency") => {
                    last.text.push_str(&p.text)
                }
                _ => merged.push(p),
            }
        }
        let mut at = 0;
        Ok(merged
            .into_iter()
            .map(|p| {
                let (from, to) = (at, at + p.text.chars().count());
                at = to;
                let inside = |(a, b): (usize, usize)| a <= from && to <= b;
                let source = if inside(spans[0]) {
                    "startRange"
                } else if inside(spans[1]) {
                    "endRange"
                } else {
                    "shared"
                };
                (p, source)
            })
            .collect())
    }

    /// A number written approximately (`~5`, the sign where a sign goes), or with a unit's or currency name's plural
    /// form given rather than its own, as a range needs.
    fn format_with(
        &self,
        loc: &Locale,
        x: &Num,
        approximately: bool,
        form: Option<Plural>,
    ) -> Result<Formatted, Unsupported> {
        let cur = match (&self.currency, self.style) {
            (Some(c), Style::Currency) => Some(currency(loc.tag, c)),
            (None, Style::Currency) => return Err("a currency format without a currency"),
            _ => None,
        };
        // The pattern: decimal, percent, currency (standard or alphabetic, plain or accounting) or currency name.
        let name_display = self.display == Display::Name;
        let symbol_text = cur.as_ref().map(|c| match self.display {
            Display::Symbol | Display::Name => c.symbol.as_str(),
            Display::Narrow => c.narrow.as_str(),
            Display::Code => c.code.as_str(),
        });
        // ICU writes a percent unit (and a percent per anything) short or narrow with the percent pattern, its sign
        // as the unit, unless the notation is compact.
        let percent_unit = self.style == Style::Unit
            && !self.notation.compact()
            && self.unit_width != super::intl_unit::Width::Long
            && self
                .unit
                .as_deref()
                .is_some_and(|u| u == "percent" || u.starts_with("percent-per-"));
        // V8 writes a compact percent as the unit percent, a hundred times the number.
        let percent_compact = self.style == Style::Percent && self.notation.compact();
        // A currency in compact notation takes the compact currency patterns, short whatever the display.
        let currency_compact = cur.is_some() && !name_display && self.notation.compact();
        let compact_forms: &[Compact] = if currency_compact {
            loc.currency_compact()
        } else {
            &loc.compact[usize::from(self.notation == Notation::Long)]
        };
        let kind = match (self.style, symbol_text) {
            (Style::Unit, _) if percent_unit => 1,
            (Style::Percent, _) if percent_compact => 0,
            (Style::Decimal | Style::Unit, _) => 0,
            (Style::Percent, _) => 1,
            (Style::Currency, _) if name_display => 0,
            (_, text) => {
                let base = if self.accounting { 4 } else { 2 };
                let standard = loc.patterns[base];
                let prefix = standard[0].find('¤') < standard[0].find('#');
                let text = text.unwrap_or_default();
                let next = if prefix {
                    text.chars().last()
                } else {
                    text.chars().next()
                };
                base + usize::from(next.is_some_and(|ch| !symbol_or_space(ch)))
            }
        };
        // A currency with a format of its own (`€1,234.56` in `en-150`) keeps its separators and patterns in another
        // numbering system, with that system's minus sign.
        let own = locale(loc.tag);
        let numbered = !std::ptr::eq(own.as_ref(), loc) && cur.as_ref().is_some_and(|c| !c.patterns.is_empty());
        let cur_sep =
            cur.as_ref()
                .and_then(|c| c.sep)
                .unwrap_or(if numbered { own.currency_sep } else { loc.currency_sep });
        let (decimal, group) = if self.style == Style::Currency {
            (cur_sep[0], cur_sep[1])
        } else {
            (loc.sym[0], loc.sym[1])
        };
        let (primary, secondary) = loc.grouping[kind];
        // The number: its parts, whether it is negative and zero after rounding, and its plural operands.
        let mut number: Vec<Part> = Vec::new();
        // The number rounded but not compacted, which ICU picks the plural form of a unit or a currency name by in
        // compact notation.
        let mut given: Option<(String, String)> = None;
        // In scientific notation plural rules read the whole number the mantissa and exponent make, as ICU does.
        let mut whole: Option<(String, String)> = None;
        let (negative, zero, int, frac, exponent, magnitude) = match x {
            Num::NaN => {
                number.push(Part {
                    kind: "nan",
                    text: loc.sym[5].into(),
                });
                (false, true, String::new(), String::new(), 0, 0)
            }
            Num::Infinite(neg) => {
                number.push(Part {
                    kind: "infinity",
                    text: loc.sym[6].into(),
                });
                (*neg, false, String::new(), String::new(), 0, 0)
            }
            Num::Finite(d) => {
                let mut d = d.clone();
                if self.style == Style::Percent && !d.is_zero() {
                    d.point += 2;
                }
                if (self.style == Style::Unit || percent_compact || name_display) && self.notation.compact() {
                    let mut g = d.clone();
                    let min_frac = self.round(&mut g);
                    given = Some(g.text(1, min_frac));
                }
                let (min_frac, shift, magnitude) = if self.notation == Notation::Standard || d.is_zero() {
                    (self.round(&mut d), 0, 0)
                } else {
                    // ICU's compact and scientific handlers: scale by the magnitude's power of ten, round, and scale
                    // again if rounding carried into the next magnitude.
                    let forms = compact_forms;
                    let multiplier = |m: i32| -> i32 {
                        match self.notation {
                            Notation::Scientific => return m,
                            Notation::Engineering => return m - m.rem_euclid(3),
                            _ => {}
                        }
                        if m < 0 {
                            return 0;
                        }
                        match forms.iter().find(|c| c.magnitude == m) {
                            Some(c) => c.shift,
                            None => forms.last().filter(|c| m > c.magnitude).map_or(0, |c| c.shift),
                        }
                    };
                    let mag = d.magnitude();
                    let mut shift = multiplier(mag);
                    let original = d.clone();
                    d.point -= shift;
                    let mut min_frac = self.round(&mut d);
                    if !d.is_zero() && d.magnitude() != mag - shift {
                        let next = multiplier(mag + 1);
                        if next != shift {
                            d = original;
                            d.point -= next;
                            min_frac = self.round(&mut d);
                            shift = next;
                        }
                    }
                    let magnitude = if d.is_zero() { 0 } else { d.magnitude() + shift };
                    (min_frac, shift, magnitude)
                };
                let (int, frac) = d.text(self.min_int, min_frac);
                let digits = |s: &str| -> String {
                    match &loc.digits {
                        Some(set) => s.chars().map(|c| set[(c as u8 - b'0') as usize]).collect(),
                        None => s.to_string(),
                    }
                };
                let min_grouping = match self.grouping {
                    Grouping::Off | Grouping::Auto => loc.min_grouping,
                    Grouping::Always => 1,
                    Grouping::Min2 => 2,
                };
                // ICU groups only when the digits above the first group are at least the minimum grouping digits.
                let mut from = 0;
                if self.grouping != Grouping::Off && primary > 0 && int.len() >= primary + min_grouping {
                    let mut cuts = vec![int.len() - primary];
                    while secondary > 0 && cuts[cuts.len() - 1] > secondary {
                        let last = cuts[cuts.len() - 1];
                        cuts.push(last - secondary);
                    }
                    for cut in cuts.into_iter().rev() {
                        number.push(Part {
                            kind: "integer",
                            text: digits(&int[from..cut]),
                        });
                        number.push(Part {
                            kind: "group",
                            text: group.into(),
                        });
                        from = cut;
                    }
                }
                number.push(Part {
                    kind: "integer",
                    text: digits(&int[from..]),
                });
                if !frac.is_empty() {
                    number.push(Part {
                        kind: "decimal",
                        text: decimal.into(),
                    });
                    number.push(Part {
                        kind: "fraction",
                        text: digits(&frac),
                    });
                }
                if matches!(self.notation, Notation::Scientific | Notation::Engineering) {
                    let mut w = d.clone();
                    w.point += shift;
                    whole = Some(w.text(1, (min_frac as i32 - shift).max(0) as usize));
                    let power = shift.unsigned_abs().to_string();
                    // ICU writes an exponent of digits outside the BMP one UTF-16 unit at a time, broken.
                    if power.len() > 1
                        && loc
                            .digits
                            .as_ref()
                            .is_some_and(|set| set.iter().any(|c| *c > '\u{ffff}'))
                    {
                        return Err("an exponent of two digits outside the BMP, which ICU writes broken");
                    }
                    number.push(Part {
                        kind: "exponentSeparator",
                        text: loc.exponent_symbol().into(),
                    });
                    if shift < 0 {
                        // The minus sign as a negative number starts, its marks included.
                        for c in loc.minus_with_marks().chars() {
                            let (kind, text) = match c {
                                '-' => ("exponentMinusSign", loc.sym[2].to_string()),
                                c => ("literal", c.to_string()),
                            };
                            match number.last_mut() {
                                Some(last) if last.kind == "literal" && kind == "literal" => last.text.push_str(&text),
                                _ => number.push(Part { kind, text }),
                            }
                        }
                    }
                    number.push(Part {
                        kind: "exponentInteger",
                        text: digits(&power),
                    });
                }
                (d.negative, d.is_zero(), int, frac, shift, magnitude)
            }
        };
        let sign = match (self.sign, negative, zero) {
            (SignDisplay::Never, ..) => None,
            (SignDisplay::Auto, true, _) => Some(false),
            (SignDisplay::Auto, false, _) => None,
            (SignDisplay::Always, neg, _) => Some(!neg),
            (SignDisplay::ExceptZero, _, true) => None,
            (SignDisplay::ExceptZero, neg, false) => Some(!neg),
            (SignDisplay::Negative, true, false) => Some(false),
            (SignDisplay::Negative, ..) => None,
        };
        let finite = matches!(x, Num::Finite(_));
        let (int, frac) = match &whole {
            Some((i, f)) => (i, f),
            None => (&int, &frac),
        };
        let operands = Operands { int, frac, exponent };
        let category = || {
            if finite && whole.is_some() {
                plural_scientific(loc.tag, &operands)
            } else if finite {
                plural(loc.tag, &operands)
            } else {
                Plural::Other
            }
        };
        // In compact notation a unit's or a currency name's form is the one of the number rounded, not compacted.
        let given_category = || match &given {
            Some((int, frac)) => plural(loc.tag, &Operands { int, frac, exponent: 0 }),
            None => category(),
        };
        // The compact form of the magnitude, if it has one: `#K`.
        let mut compact_pattern = None;
        if finite && self.notation.compact() && magnitude >= 0 {
            let forms = compact_forms;
            let entry = forms
                .iter()
                .find(|c| c.magnitude == magnitude)
                .or_else(|| forms.last().filter(|c| magnitude > c.magnitude));
            if let Some(c) = entry {
                // ICU's exact-one form is for +1 only: -1000 is "-1 millier", not "-mille".
                let one = !negative && int.trim_start_matches('0') == "1" && frac.bytes().all(|b| b == b'0');
                let p = category();
                let pattern = c
                    .exact_one
                    .filter(|_| one)
                    .or_else(|| c.forms.iter().find(|f| f.0 == p).map(|f| f.1))
                    .or_else(|| c.forms.iter().find(|f| f.0 == Plural::Other).map(|f| f.1))
                    // A currency's forms are known by samples, which may miss a form: they rarely differ.
                    .or_else(|| c.forms.first().filter(|_| currency_compact).map(|f| f.1));
                compact_pattern = Some(pattern.ok_or("a compact form ICU has no pattern for")?);
            }
        }
        let mut name = None;
        let mut outer_form = None;
        let pattern: Pair = match &cur {
            Some(c) if name_display => {
                let p = form.unwrap_or_else(given_category);
                outer_form = Some(p);
                let names = c.names.as_ref().ok_or("names of a currency no longer in use")?;
                name = Some(
                    names
                        .iter()
                        .find(|n| n.0 == p)
                        .or_else(|| names.iter().find(|n| n.0 == Plural::Other))
                        .map_or(c.code.as_str(), |n| n.1),
                );
                let set = c.name_patterns.as_ref().unwrap_or(&loc.names);
                set.iter()
                    .find(|n| n.0 == p)
                    .or_else(|| set.iter().find(|n| n.0 == Plural::Other))
                    .map(|n| n.1)
                    .ok_or("a currency name pattern")?
            }
            Some(c) => {
                let own = match (self.accounting, self.display) {
                    (false, Display::Symbol) => "s",
                    (false, Display::Code) => "c",
                    (false, _) => "n",
                    (true, Display::Symbol) => "as",
                    (true, Display::Code) => "ac",
                    (true, _) => "an",
                };
                c.patterns
                    .iter()
                    .find(|p| p.0 == own)
                    .map_or(loc.patterns[kind], |p| p.1)
            }
            None => loc.patterns[kind],
        };
        let mut chosen: String = match sign {
            None if !approximately => pattern[0].to_string(),
            None if pattern[1].contains('-') => pattern[1].to_string(),
            None => format!("{}{}", loc.patterns[0][1].split('#').next().unwrap_or("-"), pattern[0]),
            Some(false) => pattern[1].to_string(),
            Some(true) if pattern[1].contains('-') => pattern[1].to_string(),
            // A pattern whose negative has no sign gets the whole sign symbol before it, marks included: `‎+؜0`.
            Some(true) => format!("{}{}", loc.patterns[0][1].split('#').next().unwrap_or("-"), pattern[0]),
        };
        if numbered && self.display != Display::Name {
            chosen = chosen.replacen(&own.minus_with_marks(), &loc.minus_with_marks(), 1);
        }
        // The sign goes around the compact form (`-ද1.2`, `+mille`), unless CLDR gives the form its own
        // negative, marked `~`, which keeps it next to the number (`elfu -1.2`).
        if let (Some(c), true) = (compact_pattern, currency_compact) {
            // The whole pattern, with its own negative after `~` or `-` before it.
            // The minus sign goes with its marks; a negative stored for the locale's own numbering system has
            // the marks of that system's sign, which another system's replace.
            let (positive, negative) = c.split_once('~').unwrap_or((c, ""));
            let minus = loc.minus_with_marks();
            chosen = match sign {
                None if !approximately => positive.to_string(),
                _ if !negative.is_empty() => negative.replacen(&locale(loc.tag).minus_with_marks(), &minus, 1),
                _ => format!("{minus}{positive}"),
            };
        } else if let Some(c) = compact_pattern {
            // A `-` of a compact pattern is the minus sign, marks and all (`miliãu\u{61c}-ita`).
            let minus = loc.minus_with_marks();
            let c = c.replace('-', &minus);
            let signed = format!("{minus}#");
            chosen = match c.strip_prefix('~') {
                // The sign stays with the number, and a currency name where it was: `yuro elfu 1.2`.
                Some(own) if chosen.contains(&signed) => chosen.replacen(&signed, &own.replacen('#', &signed, 1), 1),
                Some(own) => chosen.replacen('#', own, 1),
                // The compact pattern stands for the whole decimal pattern but its sign: ICU writes no other text of it
                // (`standart onluq kəsr`, the decimal pattern of Azerbaijani with Arabic digits).
                None => {
                    let decimal = self.style == Style::Decimal;
                    let sign = |t: &str| -> String {
                        t.chars()
                            .filter(|c| !decimal || matches!(c, '-' | '\u{200e}' | '\u{200f}' | '\u{61c}'))
                            .collect()
                    };
                    let (before, after) = chosen.split_once('#').unwrap_or((&chosen, ""));
                    format!("{}{c}{}", sign(before), sign(after))
                }
            };
        }
        let sign_text = match sign {
            Some(true) => loc.sym[3],
            _ => loc.sym[2],
        };
        let sign_kind = if sign == Some(true) { "plusSign" } else { "minusSign" };
        let number_first = number.first().and_then(|p| p.text.chars().next());
        let number_last = number.last().and_then(|p| p.text.chars().last());
        let digit = |c: Option<char>| c.is_some_and(is_digit);
        let mut parts: Vec<Part> = Vec::new();
        let mut literal = String::new();
        let flush = |parts: &mut Vec<Part>, literal: &mut String| {
            if !literal.is_empty() {
                parts.push(Part {
                    kind: "literal",
                    text: std::mem::take(literal),
                });
            }
        };
        let tokens: Vec<char> = chosen.chars().collect();
        let (mut i, mut last_digit_part, mut spaced_before, mut spaced_after) = (0, None, false, false);
        // Where the number's own parts are, and how many parts of a unit's or currency name's pattern go around.
        let (mut core, mut outer, mut name_at) = ((0, 0), (0, 0), None);
        while i < tokens.len() {
            match tokens[i] {
                '#' => {
                    // ICU's currency spacing: a letter of the symbol right before or after a digit gets a space.
                    if let (Some(s), Some('¤')) = (symbol_text, i.checked_sub(1).map(|j| tokens[j])) {
                        if s.chars().last().is_some_and(|c| !symbol_or_space(c)) && digit(number_first) {
                            literal.push('\u{a0}');
                            spaced_before = true;
                        }
                    }
                    flush(&mut parts, &mut literal);
                    core.0 = parts.len();
                    parts.append(&mut number);
                    core.1 = parts.len();
                    last_digit_part = Some(parts.len() - 1);
                    if let (Some(s), Some('¤')) = (symbol_text, tokens.get(i + 1)) {
                        if s.chars().next().is_some_and(|c| !symbol_or_space(c)) && digit(number_last) {
                            if name_display {
                                return Err("a currency name after a number with a space ICU adds");
                            }
                            literal.push('\u{a0}');
                            spaced_after = true;
                        }
                    }
                }
                '-' => {
                    // The marks of the locale's sign are the sign's: the approximately sign goes before them, and
                    // without a sign they go with it (`~‎-5`, `~5`).
                    let negative = loc.patterns[0][1];
                    let (marks_before, marks_after) = negative[..negative.find('#').unwrap_or(0)]
                        .split_once('-')
                        .unwrap_or(("", ""));
                    let own_marks = approximately && !marks_before.is_empty() && literal.ends_with(marks_before);
                    if own_marks {
                        literal.truncate(literal.len() - marks_before.len());
                    }
                    flush(&mut parts, &mut literal);
                    if approximately {
                        parts.push(Part {
                            kind: "approximatelySign",
                            text: loc.approximately_symbol().into(),
                        });
                        if sign.is_some() && own_marks {
                            literal.push_str(marks_before);
                            flush(&mut parts, &mut literal);
                        }
                        if sign.is_none() && !marks_after.is_empty() {
                            let rest: String = tokens[i + 1..].iter().collect();
                            if rest.starts_with(marks_after) {
                                i += marks_after.chars().count();
                            }
                        }
                    }
                    // A plus sign with marks of its own has them in place of the minus sign's.
                    let plus_marks = loc.plus_marks.filter(|_| sign == Some(true) && !approximately);
                    if let Some((before, _)) = plus_marks {
                        if let Some(n) = parts
                            .last()
                            .filter(|p| p.kind == "literal" && p.text.ends_with(marks_before))
                        {
                            let keep = n.text.len() - marks_before.len();
                            let last = parts.len() - 1;
                            parts[last].text.truncate(keep);
                            if parts[last].text.is_empty() {
                                parts.pop();
                            }
                        }
                        literal.push_str(before);
                        flush(&mut parts, &mut literal);
                    }
                    // A `-` in a pattern with no sign shown is text of the pattern (`biliãu-ita`).
                    if sign.is_some() || !approximately {
                        parts.push(Part {
                            kind: sign_kind,
                            text: sign_text.into(),
                        });
                    }
                    if let Some((_, after)) = plus_marks {
                        let rest: String = tokens[i + 1..].iter().collect();
                        if !marks_after.is_empty() && rest.starts_with(marks_after) {
                            i += marks_after.chars().count();
                        }
                        literal.push_str(after);
                    }
                }
                '%' if self.style == Style::Percent || percent_unit => {
                    flush(&mut parts, &mut literal);
                    parts.push(Part {
                        kind: if percent_unit { "unit" } else { "percentSign" },
                        text: loc.sym[4].into(),
                    });
                }
                '¤' => {
                    flush(&mut parts, &mut literal);
                    parts.push(Part {
                        kind: "currency",
                        text: symbol_text.unwrap_or_default().into(),
                    });
                }
                'N' if name.is_some() => {
                    flush(&mut parts, &mut literal);
                    name_at = Some(parts.len());
                    parts.push(Part {
                        kind: "currency",
                        text: name.unwrap_or_default().into(),
                    });
                }
                '[' => {
                    let end = tokens[i..]
                        .iter()
                        .position(|c| *c == ']')
                        .map_or(tokens.len(), |p| i + p);
                    flush(&mut parts, &mut literal);
                    parts.push(Part {
                        kind: "compact",
                        text: tokens[i + 1..end].iter().collect(),
                    });
                    i = end;
                }
                c => literal.push(c),
            }
            i += 1;
        }
        flush(&mut parts, &mut literal);
        // A unit's pattern goes around everything else: `{0} km/h`, `摂氏 {0} 度`.
        if (self.style == Style::Unit && !percent_unit) || percent_compact {
            let (unit, width) = if percent_compact {
                ("percent", super::intl_unit::Width::Short)
            } else {
                (
                    self.unit.as_deref().ok_or("a unit format without a unit")?,
                    self.unit_width,
                )
            };
            let forms = super::intl_unit::patterns(&loc.tag.replace('-', "_"), unit, width)
                .map_err(|_| "a unit ICU's unit data does not name here")?;
            let p = form.unwrap_or_else(given_category);
            outer_form = Some(p);
            let pattern = forms
                .iter()
                .find(|f| f.0 == p)
                .or_else(|| forms.iter().find(|f| f.0 == Plural::Other))
                .map(|f| f.1.as_str())
                .ok_or("a unit pattern")?;
            // A pattern with no number (`متران`, two meters) is written instead of the number.
            let (all, before, middle) = match pattern.split_once("{0}") {
                Some((before, after)) => {
                    let mut all = unit_affix(before);
                    let before = all.len();
                    let middle = parts.len();
                    all.append(&mut parts);
                    all.extend(unit_affix(after));
                    (all, before, middle)
                }
                None => {
                    parts.clear();
                    core = (0, 0);
                    (unit_affix(pattern), 0, 0)
                }
            };
            // Literal text next to literal text is one part; `at` is where each part went.
            let mut at = Vec::with_capacity(all.len());
            for part in all {
                match parts.last_mut() {
                    Some(last) if last.kind == "literal" && part.kind == "literal" => last.text.push_str(&part.text),
                    _ => parts.push(part),
                }
                at.push(parts.len() - 1);
            }
            if core.1 > core.0 {
                core = (at[before + core.0], at[before + core.1 - 1] + 1);
            }
            let prefix = if before > 0 { at[before - 1] + 1 } else { 0 };
            let suffix = match middle {
                0 => parts.len(),
                m => parts.len() - (at[before + m - 1] + 1),
            };
            outer = (prefix, suffix);
        }
        // ICU writes a currency name after a symbol it spaces with the number's last character moved to the end:
        // `-ADP 1.234.567, Andorra Pezetası5`. Its parts are no longer the number's, so only the text is kept.
        let misplaced = if name_display && spaced_before {
            last_digit_part
        } else {
            None
        };
        // A currency name and the text between it and the number go around the rest, as ICU's long name does.
        if name_display && core.1 > core.0 {
            // The name, not a symbol the pattern also writes (`JP¥ 3 Japanese yen`).
            match name_at {
                Some(n) if n >= core.1 => {
                    // A name CLDR writes after the symbol (`3 JP¥ ienes japoneses`) is one part, but the symbol is
                    // the pattern's: it is split here and joined again when written.
                    let lead = symbol_text.map(|s| format!("{s} "));
                    let start = match lead
                        .as_deref()
                        .and_then(|l| parts[n].text.strip_prefix(l).map(|r| (l, r)))
                    {
                        Some((l, rest)) => {
                            let rest = Part {
                                kind: "currency",
                                text: format!(" {rest}"),
                            };
                            parts[n].text = l.trim_end().into();
                            parts.insert(n + 1, rest);
                            n + 1
                        }
                        None => parts[core.1..n]
                            .iter()
                            .rposition(|p| p.kind != "literal")
                            .map_or(core.1, |k| core.1 + k + 1),
                    };
                    outer = (0, parts.len() - start);
                }
                Some(n) => {
                    let end = parts[n + 1..core.0]
                        .iter()
                        .position(|p| p.kind != "literal")
                        .map_or(core.0, |k| n + 1 + k);
                    outer = (end, 0);
                }
                None => {}
            }
        }
        Ok(Formatted {
            parts,
            misplaced,
            core,
            outer,
            form: outer_form,
            spaced: (spaced_before, spaced_after),
        })
    }
}

/// The text of a unit pattern before or after its number: the unit's own words, with the white space around them
/// as literal text.
fn unit_affix(text: &str) -> Vec<Part> {
    // ICU's ignorables: white space and the bidi controls.
    let ignorable = |c: char| {
        c.is_whitespace()
            || matches!(c, '\u{61c}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
    };
    let core = text.trim_matches(ignorable);
    let start = text.len() - text.trim_start_matches(ignorable).len();
    let mut out = Vec::new();
    let mut push = |kind: &'static str, t: &str| {
        if !t.is_empty() {
            out.push(Part {
                kind,
                text: t.to_string(),
            });
        }
    };
    if core.is_empty() {
        push("literal", text);
        return out;
    }
    push("literal", &text[..start]);
    push("unit", core);
    push("literal", &text[start + core.len()..]);
    out
}

/// A format's parts in the five pieces a range compares.
type Pieces<'a> = (&'a [Part], &'a [Part], &'a [Part], &'a [Part], &'a [Part]);

/// What a format wrote: its parts, and the part whose last character ICU writes at the very end instead.
pub struct Formatted {
    pub parts: Vec<Part>,
    pub misplaced: Option<usize>,
    /// Where the number's own parts are (digits, separators, exponent), as indexes into `parts`.
    core: (usize, usize),
    /// How many parts at the start and at the end a unit's or currency name's pattern wrote.
    outer: (usize, usize),
    /// The plural form of the unit or currency name written, if one was.
    form: Option<Plural>,
    /// Whether ICU's currency spacing put a space before the number and after it.
    spaced: (bool, bool),
}

impl Formatted {
    /// The parts in five pieces: a unit's or currency name's text before, the pattern's affixes before, the number,
    /// the affixes after, and the unit's text after.
    fn pieces(&self) -> Pieces<'_> {
        let p = &self.parts[..];
        let end = p.len() - self.outer.1;
        (
            &p[..self.outer.0],
            &p[self.outer.0..self.core.0],
            &p[self.core.0..self.core.1],
            &p[self.core.1..end],
            &p[end..],
        )
    }

    pub fn text(mut self) -> String {
        let moved = self
            .misplaced
            .and_then(|i| self.parts.get_mut(i))
            .and_then(|p| p.text.pop());
        let mut out: String = self.parts.into_iter().map(|p| p.text).collect();
        out.extend(moved);
        out
    }
}

fn symbol_or_space(c: char) -> bool {
    static RE: OnceLock<regex::Regex> = OnceLock::new();
    let re = RE.get_or_init(|| regex::Regex::new(r"^[\p{S}\p{Z}]$").unwrap());
    let mut buf = [0u8; 4];
    re.is_match(c.encode_utf8(&mut buf))
}

fn is_digit(c: char) -> bool {
    static RE: OnceLock<regex::Regex> = OnceLock::new();
    let re = RE.get_or_init(|| regex::Regex::new(r"^\p{Nd}$").unwrap());
    let mut buf = [0u8; 4];
    re.is_match(c.encode_utf8(&mut buf))
}

/// Parts with a currency symbol and the name split from it (`JP¥`, ` ienes japoneses`) joined again.
fn join_names(parts: Vec<Part>) -> Vec<Part> {
    let mut out: Vec<Part> = Vec::with_capacity(parts.len());
    for p in parts {
        match out.last_mut() {
            Some(last) if last.kind == "currency" && p.kind == "currency" => last.text.push_str(&p.text),
            _ => out.push(p),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fmt(tag: &'static str, f: &Format, x: f64) -> String {
        f.format(&locale(tag), &Num::from_f64(x)).unwrap().text()
    }

    fn decimal() -> Format {
        Format {
            style: Style::Decimal,
            currency: None,
            display: Display::Symbol,
            accounting: false,
            min_int: 1,
            min_frac: 0,
            max_frac: 3,
            min_sig: 1,
            max_sig: 21,
            rounding: RoundingType::Fraction,
            mode: RoundingMode::HalfExpand,
            increment: 1,
            strip_if_integer: false,
            grouping: Grouping::Auto,
            notation: Notation::Standard,
            sign: SignDisplay::Auto,
            unit: None,
            unit_width: crate::logic::intl_unit::Width::Short,
        }
    }

    #[test]
    fn decimals_round_half_away_from_zero_on_the_decimal_value() {
        let f = decimal();
        assert_eq!(fmt("en", &f, 1234567.891), "1,234,567.891");
        assert_eq!(fmt("en", &f, 999.9995), "1,000");
        assert_eq!(fmt("en", &f, -0.0001), "-0");
        assert_eq!(fmt("es", &f, 1234.0), "1234");
        assert_eq!(fmt("en-IN", &f, 12345678.0), "1,23,45,678");
    }

    #[test]
    fn plural_rules_read_every_operand() {
        let ru = |int: &str, frac: &str| plural("ru", &Operands { int, frac, exponent: 0 });
        assert_eq!(ru("1", ""), Plural::One);
        assert_eq!(ru("3", ""), Plural::Few);
        assert_eq!(ru("11", ""), Plural::Many);
        assert_eq!(ru("1", "5"), Plural::Other);
    }
}
