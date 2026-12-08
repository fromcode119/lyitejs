//! Dates written for a locale: `toLocaleDateString`, `toLocaleTimeString` and `toLocaleString` on a `Date`, for
//! the locales and the option sets the translated apps use, byte for byte as Node's ICU writes them. Anything else
//! is reported as not translatable, so the page is left to another renderer rather than written differently.

use super::interp::{Interp, R};
use super::value::V;

#[derive(Clone, Copy, PartialEq)]
enum Locale {
    Bg,
    EnUs,
    EnGb,
}

/// Which method asked: each fills in different fields when the options name none.
#[derive(Clone, Copy, PartialEq)]
pub enum Wants {
    Date,
    Time,
    Both,
}

#[derive(Clone, Copy, PartialEq)]
enum Month {
    Numeric,
    Short,
    Long,
}

#[derive(Clone, Copy, PartialEq)]
enum Time {
    /// `hour`, `minute` and `second` numeric: what a method fills in.
    Full,
    /// `hour` and `minute` two digits.
    HourMinute,
    /// `timeStyle: "short"`.
    Short,
}

#[derive(Default)]
struct Fields {
    weekday: bool,
    day: bool,
    month: Option<Month>,
    year: bool,
    hour: bool,
    minute: bool,
    second: bool,
    date_style: Option<Month>,
    time_style: bool,
}

const BG_MONTHS: [&str; 12] = [
    "януари",
    "февруари",
    "март",
    "април",
    "май",
    "юни",
    "юли",
    "август",
    "септември",
    "октомври",
    "ноември",
    "декември",
];
const BG_DAYS: [&str; 7] = [
    "неделя",
    "понеделник",
    "вторник",
    "сряда",
    "четвъртък",
    "петък",
    "събота",
];
const EN_MONTHS: [&str; 12] = [
    "January",
    "February",
    "March",
    "April",
    "May",
    "June",
    "July",
    "August",
    "September",
    "October",
    "November",
    "December",
];
const EN_US_SHORT: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];
const EN_GB_SHORT: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sept", "Oct", "Nov", "Dec",
];
const EN_DAYS: [&str; 7] = [
    "Sunday",
    "Monday",
    "Tuesday",
    "Wednesday",
    "Thursday",
    "Friday",
    "Saturday",
];

/// The parts of a time, in UTC: the only time zone a render has.
pub struct Parts {
    pub year: i64,
    pub month: usize,
    pub day: i64,
    pub hour: i64,
    pub minute: i64,
    pub second: i64,
    pub weekday: usize,
}

impl Interp<'_> {
    pub fn locale_date(&self, parts: Option<Parts>, wants: Wants, locale: &V, options: &V) -> R<V> {
        let locale = match locale {
            V::Undef => Locale::EnUs,
            l => match &*self.to_str(l)? {
                "en" | "en-US" => Locale::EnUs,
                "en-GB" => Locale::EnGb,
                "bg" | "bg-BG" => Locale::Bg,
                other => return self.unsupported(format!("dates written for the locale {other}")),
            },
        };
        let mut f = self.date_fields(options)?;
        let Some(p) = parts else {
            return Ok(V::str("Invalid Date"));
        };
        let styled = f.date_style.is_some() || f.time_style;
        let has_date = f.weekday || f.day || f.month.is_some() || f.year;
        let has_time = f.hour || f.minute || f.second;
        if styled && (has_date || has_time) {
            return self.unsupported("date options that mix a style with fields");
        }
        if wants == Wants::Date && f.time_style {
            return self.type_error("Invalid option : timeStyle");
        }
        if wants == Wants::Time && f.date_style.is_some() {
            return self.type_error("Invalid option : dateStyle");
        }
        if !styled {
            let fill_date = match wants {
                Wants::Date => !has_date,
                Wants::Both => !has_date && !has_time,
                Wants::Time => false,
            };
            let fill_time = match wants {
                Wants::Time => !has_time,
                Wants::Both => !has_date && !has_time,
                Wants::Date => false,
            };
            if fill_date {
                (f.day, f.month, f.year) = (true, Some(Month::Numeric), true);
            }
            if fill_time {
                (f.hour, f.minute, f.second) = (true, true, true);
            }
        }
        let time = match (f.hour, f.minute, f.second, f.time_style) {
            (false, false, false, false) => None,
            (_, _, _, true) => Some(Time::Short),
            (true, true, true, false) if !has_time => Some(Time::Full),
            (true, true, false, false) => Some(Time::HourMinute),
            _ => return self.unsupported("these time fields in a date written for a locale"),
        };
        let date = if let Some(style) = f.date_style {
            Some(self.date_text(locale, false, true, Some(style), true, &p)?)
        } else if f.weekday || f.day || f.month.is_some() || f.year {
            Some(self.date_text(locale, f.weekday, f.day, f.month, f.year, &p)?)
        } else {
            None
        };
        let long = f.date_style == Some(Month::Long) || (f.date_style.is_none() && f.month == Some(Month::Long));
        let time = time.map(|t| time_text(locale, t, &p));
        Ok(V::str(&match (date, time) {
            (Some(d), Some(t)) if long => format!("{d} {} {t}", if locale == Locale::Bg { "в" } else { "at" }),
            (Some(d), Some(t)) => format!("{d}, {t}"),
            (Some(d), None) => d,
            (None, Some(t)) => t,
            (None, None) => String::new(),
        }))
    }

    fn date_fields(&self, options: &V) -> R<Fields> {
        let mut f = Fields::default();
        let V::Obj(o) = options else {
            if options.is_nullish() {
                return Ok(f);
            }
            return self.unsupported("date options that are not an object");
        };
        for key in self.own_keys(o)? {
            let value = self.get_str(options, &key)?;
            if matches!(value, V::Undef) {
                continue;
            }
            let value = self.to_str(&value)?;
            match (&*key, &*value) {
                ("timeZone", "UTC" | "Etc/UTC") => {}
                ("weekday", "long") => f.weekday = true,
                ("day", "numeric") => f.day = true,
                ("month", "numeric") => f.month = Some(Month::Numeric),
                ("month", "short") => f.month = Some(Month::Short),
                ("month", "long") => f.month = Some(Month::Long),
                ("year", "numeric") => f.year = true,
                ("hour", "2-digit") => f.hour = true,
                ("minute", "2-digit") => f.minute = true,
                ("dateStyle", "medium") => f.date_style = Some(Month::Short),
                ("dateStyle", "long") => f.date_style = Some(Month::Long),
                ("timeStyle", "short") => f.time_style = true,
                _ => return self.unsupported(format!("the date option {key}: {value}")),
            }
        }
        Ok(f)
    }

    fn date_text(
        &self,
        locale: Locale,
        weekday: bool,
        day: bool,
        month: Option<Month>,
        year: bool,
        p: &Parts,
    ) -> R<String> {
        use Month::*;
        let (d, y, m) = (p.day, p.year, p.month);
        let text = match (locale, weekday, day, month, year) {
            (Locale::Bg, false, true, Some(Numeric | Short), true) => format!("{d}.{:02}.{y} г.", m + 1),
            (Locale::Bg, false, true, Some(Long), true) => format!("{d} {} {y} г.", BG_MONTHS[m]),
            (Locale::Bg, true, true, Some(Long), false) => format!("{}, {d} {}", BG_DAYS[p.weekday], BG_MONTHS[m]),
            (Locale::Bg, false, false, Some(Long), false) => BG_MONTHS[m].to_string(),
            (Locale::Bg, false, true, Some(Long), false) => format!("{d} {}", BG_MONTHS[m]),
            (Locale::Bg, false, true, Some(Short), false) => format!("{d}.{:02}", m + 1),
            (Locale::Bg, false, false, Some(Long), true) => format!("{} {y} г.", BG_MONTHS[m]),
            (Locale::Bg, true, true, Some(Long), true) => {
                format!("{}, {d} {} {y} г.", BG_DAYS[p.weekday], BG_MONTHS[m])
            }
            (Locale::EnUs, false, true, Some(Numeric), true) => format!("{}/{d}/{y}", m + 1),
            (Locale::EnUs, false, true, Some(Long), true) => format!("{} {d}, {y}", EN_MONTHS[m]),
            (Locale::EnUs, false, true, Some(Short), true) => format!("{} {d}, {y}", EN_US_SHORT[m]),
            (Locale::EnUs, true, true, Some(Long), false) => format!("{}, {} {d}", EN_DAYS[p.weekday], EN_MONTHS[m]),
            (Locale::EnUs, false, true, Some(Long), false) => format!("{} {d}", EN_MONTHS[m]),
            (Locale::EnUs, false, true, Some(Short), false) => format!("{} {d}", EN_US_SHORT[m]),
            (Locale::EnUs, true, true, Some(Long), true) => {
                format!("{}, {} {d}, {y}", EN_DAYS[p.weekday], EN_MONTHS[m])
            }
            (Locale::EnGb, false, true, Some(Numeric), true) => format!("{d:02}/{:02}/{y}", m + 1),
            (Locale::EnGb, false, true, Some(Long), true) => format!("{d} {} {y}", EN_MONTHS[m]),
            (Locale::EnGb, false, true, Some(Short), true) => format!("{d} {} {y}", EN_GB_SHORT[m]),
            (Locale::EnGb, true, true, Some(Long), false) => format!("{} {d} {}", EN_DAYS[p.weekday], EN_MONTHS[m]),
            (Locale::EnGb, false, true, Some(Long), false) => format!("{d} {}", EN_MONTHS[m]),
            (Locale::EnGb, false, true, Some(Short), false) => format!("{d} {}", EN_GB_SHORT[m]),
            (Locale::EnGb, true, true, Some(Long), true) => format!("{}, {d} {} {y}", EN_DAYS[p.weekday], EN_MONTHS[m]),
            (Locale::EnUs | Locale::EnGb, false, false, Some(Long), false) => EN_MONTHS[m].to_string(),
            (Locale::EnUs | Locale::EnGb, false, false, Some(Long), true) => format!("{} {y}", EN_MONTHS[m]),
            _ => return self.unsupported("these date fields in a date written for a locale"),
        };
        Ok(text)
    }
}

fn time_text(locale: Locale, time: Time, p: &Parts) -> String {
    let (h, m, s) = (p.hour, p.minute, p.second);
    match locale {
        Locale::Bg => match time {
            Time::Full => format!("{h:02}:{m:02}:{s:02} ч."),
            Time::HourMinute => format!("{h:02}:{m:02}"),
            Time::Short => format!("{h}:{m:02}"),
        },
        Locale::EnGb => match time {
            Time::Full => format!("{h:02}:{m:02}:{s:02}"),
            Time::HourMinute | Time::Short => format!("{h:02}:{m:02}"),
        },
        Locale::EnUs => {
            let twelve = if h % 12 == 0 { 12 } else { h % 12 };
            let half = if h < 12 { "AM" } else { "PM" };
            match time {
                Time::Full => format!("{twelve}:{m:02}:{s:02} {half}"),
                Time::HourMinute => format!("{twelve:02}:{m:02} {half}"),
                Time::Short => format!("{twelve}:{m:02} {half}"),
            }
        }
    }
}

// ---- language tags: `Intl.getCanonicalLocales`, `Intl.DisplayNames` (languages, in English), `Intl.Locale` ----------

use super::interp::Ctl;
use super::intl_data::{
    ALIASES, ALIASES_IN_TAG, LIKELY, NAMES, REGION_ALIASES, REGION_SCRIPT, SCRIPT_REGION, UND_REGION, UND_SCRIPT,
};
use super::value::{Kind, Slot, O};
use std::rc::Rc;

/// A language tag split into its parts, each in its canonical case.
#[derive(Clone, PartialEq, Debug)]
pub struct Tag {
    pub language: String,
    pub script: Option<String>,
    pub region: Option<String>,
    pub variants: Vec<String>,
}

#[derive(Debug, PartialEq)]
pub enum Parsed {
    Tag(Tag),
    /// Not a language tag at all: `RangeError` in JavaScript.
    Invalid,
    /// A tag with a `-u-`/`-x-` extension, which is not supported here.
    Extension,
}

fn find<'a>(table: &'a [(&str, &str)], key: &str) -> Option<&'a str> {
    table.binary_search_by(|(k, _)| (*k).cmp(key)).ok().map(|i| table[i].1)
}

type Likely = (&'static str, &'static str, &'static str);

/// `language` → (maximized language, script, region), read from the packed table on first use.
fn likely(language: &str) -> Option<Likely> {
    static TABLE: std::sync::OnceLock<std::collections::HashMap<&'static str, Likely>> = std::sync::OnceLock::new();
    let table = TABLE.get_or_init(|| {
        let blank = |s: &'static str| if s == "-" { "" } else { s };
        LIKELY
            .lines()
            .filter_map(|line| {
                let mut p = line.split(' ');
                let (key, script, region) = (p.next()?, p.next()?, p.next()?);
                Some((key, (p.next().unwrap_or(key), blank(script), blank(region))))
            })
            .collect()
    });
    table.get(language).copied()
}

fn alpha(s: &str, lengths: std::ops::RangeInclusive<usize>) -> bool {
    lengths.contains(&s.len()) && s.bytes().all(|b| b.is_ascii_alphabetic())
}

impl std::fmt::Display for Tag {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.language)?;
        for part in self.script.iter().chain(self.region.iter()).chain(self.variants.iter()) {
            write!(f, "-{part}")?;
        }
        Ok(())
    }
}

/// Parse and canonicalise a tag as `Intl.getCanonicalLocales` does: case, a deprecated or three-letter code
/// replaced by its canonical one (`iw` → `he`, `eng` → `en`, `sh` → `sr-Latn`), variants sorted.
pub fn parse_tag(text: &str) -> Parsed {
    parse_tag_as(text, false)
}

/// `parse_tag`, for an `Intl.Locale` when `locale` is set: a few codes then canonicalise even standing alone.
pub fn parse_tag_as(text: &str, locale: bool) -> Parsed {
    let mut parts = text.split('-');
    let Some(first) = parts.next() else {
        return Parsed::Invalid;
    };
    if !(alpha(first, 2..=3) || alpha(first, 5..=8)) {
        return Parsed::Invalid;
    }
    let mut tag = Tag {
        language: first.to_ascii_lowercase(),
        script: None,
        region: None,
        variants: Vec::new(),
    };
    let rest: Vec<&str> = parts.collect();
    let mut i = 0;
    if rest.get(i).is_some_and(|p| alpha(p, 4..=4)) {
        let p = rest[i].to_ascii_lowercase();
        tag.script = Some(p[..1].to_ascii_uppercase() + &p[1..]);
        i += 1;
    }
    if let Some(p) = rest.get(i) {
        if alpha(p, 2..=2) || (p.len() == 3 && p.bytes().all(|b| b.is_ascii_digit())) {
            tag.region = Some(p.to_ascii_uppercase());
            i += 1;
        }
    }
    for (k, p) in rest[i..].iter().enumerate() {
        // A singleton opens an extension; one with nothing after it is not a tag at all.
        if p.len() == 1 && i + k + 1 == rest.len() {
            return Parsed::Invalid;
        }
        if p.len() == 1 {
            return if p.bytes().all(|b| b.is_ascii_alphanumeric()) {
                Parsed::Extension
            } else {
                Parsed::Invalid
            };
        }
        let variant = (5..=8).contains(&p.len()) || (p.len() == 4 && p.as_bytes()[0].is_ascii_digit());
        if !variant || !p.bytes().all(|b| b.is_ascii_alphanumeric()) {
            return Parsed::Invalid;
        }
        let v = p.to_ascii_lowercase();
        if tag.variants.contains(&v) {
            return Parsed::Invalid;
        }
        tag.variants.push(v);
    }
    tag.variants.sort();
    let alone = tag.script.is_none() && tag.region.is_none() && tag.variants.is_empty();
    if let Some(alias) = find(ALIASES_IN_TAG, &tag.language).filter(|_| locale || !alone) {
        tag.language = alias.to_string();
    }
    if let Some(alias) = find(ALIASES, &tag.language) {
        let mut a = alias.split('-');
        tag.language = a.next().unwrap_or_default().to_string();
        for part in a {
            if alpha(part, 4..=4) {
                tag.script.get_or_insert_with(|| part.to_string());
            } else {
                tag.region.get_or_insert_with(|| part.to_string());
            }
        }
    }
    // A deprecated or numeric region: with several replacements, the likely region of the language when it is one.
    if let Some(list) = tag.region.as_deref().and_then(|r| find(REGION_ALIASES, r)) {
        let first = list.split(' ').next().unwrap_or_default();
        let base = Tag {
            region: None,
            variants: Vec::new(),
            ..tag.clone()
        };
        let likely = maximize(&base).and_then(|m| m.region);
        let region = likely.filter(|r| list.contains(' ') && list.split(' ').any(|o| o == r));
        tag.region = Some(region.unwrap_or_else(|| first.to_string()));
    }
    Parsed::Tag(tag)
}

/// What `new Intl.Locale(tag).maximize()` gives: the likely script and region filled in from CLDR.
pub fn maximize(tag: &Tag) -> Option<Tag> {
    let Some((language, script0, region0)) = likely(&tag.language) else {
        return Some(tag.clone());
    };
    if tag.language == "und" && (tag.script.is_some() || tag.region.is_some()) {
        let three = |table: &[(&'static str, &'static str, &'static str)], key: &str| {
            table
                .binary_search_by(|(k, ..)| (*k).cmp(key))
                .ok()
                .map(|i| (table[i].1, table[i].2))
        };
        let (language, script, region) = match (&tag.script, &tag.region) {
            (None, Some(r)) => {
                let (l, s) = three(UND_REGION, r)?;
                (l, s.to_string(), r.clone())
            }
            (Some(s), None) => {
                let (l, r) = three(UND_SCRIPT, s)?;
                (l, s.clone(), r.to_string())
            }
            _ => return None,
        };
        let some = |s: String| (!s.is_empty()).then_some(s);
        return Some(Tag {
            language: language.to_string(),
            script: some(script),
            region: some(region),
            variants: tag.variants.clone(),
        });
    }
    let some = |s: &str| (!s.is_empty()).then(|| s.to_string());
    let script = match (&tag.script, &tag.region) {
        (Some(s), _) => Some(s.clone()),
        (None, Some(r)) => find(REGION_SCRIPT, &format!("{}-{r}", tag.language)).map_or_else(|| some(script0), some),
        (None, None) => some(script0),
    };
    let region = match (&tag.region, &tag.script) {
        (Some(r), _) => Some(r.clone()),
        (None, Some(s)) => find(SCRIPT_REGION, &format!("{}-{s}", tag.language)).map_or_else(|| some(region0), some),
        (None, None) => some(region0),
    };
    Some(Tag {
        language: language.to_string(),
        script,
        region,
        variants: tag.variants.clone(),
    })
}

/// The English name `Intl.DisplayNames` gives a bare language code, if it names one.
pub fn language_name(code: &str) -> Option<&'static str> {
    find(NAMES, code)
}

/// What V8 says of a list's tag that is not one: a tag cut off after a dash or a singleton is "invalid", anything
/// else "incorrect".
pub fn invalid_tag_message(text: &str) -> String {
    let parts: Vec<&str> = text.split('-').collect();
    let first = parts[0];
    let last = parts[parts.len() - 1];
    let cut_off = parts.len() > 1
        && (last.is_empty() || last.len() == 1)
        && parts[1..parts.len() - 1].iter().all(|p| !p.is_empty());
    if (alpha(first, 2..=3) || alpha(first, 5..=8)) && cut_off {
        format!("Invalid language tag: {}", text.to_ascii_lowercase())
    } else {
        "Incorrect locale information provided".to_string()
    }
}

impl Interp<'_> {
    fn range_error<T>(&self, message: &str) -> R<T> {
        Err(Ctl::Throw(self.error("RangeError", message)))
    }

    fn tag_of(&self, value: &V) -> R<Tag> {
        self.tag_of_as(value, false)
    }

    fn tag_of_as(&self, value: &V, locale: bool) -> R<Tag> {
        if !matches!(value, V::Str(_) | V::Obj(_)) {
            return self.type_error("Language ID should be string or object.");
        }
        let text = self.to_str(value)?;
        match parse_tag_as(&text, locale) {
            Parsed::Tag(t) => Ok(t),
            Parsed::Invalid if locale && text.is_empty() => {
                self.range_error("First argument to Intl.Locale constructor can't be empty or missing")
            }
            Parsed::Invalid if locale => self.range_error("Incorrect locale information provided"),
            Parsed::Invalid => self.range_error(&invalid_tag_message(&text)),
            Parsed::Extension => self.unsupported(format!("the locale {text}, which has an extension")),
        }
    }

    /// `Intl.getCanonicalLocales(locales)`.
    pub fn canonical_locales(&self, locales: &V) -> R<V> {
        let items = match locales {
            V::Undef => vec![],
            V::Str(_) => vec![locales.clone()],
            other => self.iterate(other)?,
        };
        let mut out: Vec<String> = Vec::new();
        for item in &items {
            let tag = self.tag_of(item)?.to_string();
            if !out.contains(&tag) {
                out.push(tag);
            }
        }
        Ok(self.array(out.iter().map(|s| V::str(s)).collect()))
    }

    /// `new Intl.DisplayNames(locales, options)` and `new Intl.Locale(tag)`.
    pub fn construct_intl(&self, name: &str, args: &[V]) -> R<V> {
        let a = |i: usize| args.get(i).cloned().unwrap_or(V::Undef);
        if name == "Intl.Locale" {
            if !a(1).is_nullish() {
                return self.unsupported("new Intl.Locale() with options");
            }
            let tag = self.tag_of_as(&a(0), true)?;
            let proto = self.cached_proto("Intl.Locale.prototype", |p| {
                for key in ["language", "script", "region", "baseName"] {
                    let getter = match key {
                        "language" => self.native("intl.locale.language"),
                        "script" => self.native("intl.locale.script"),
                        "region" => self.native("intl.locale.region"),
                        _ => self.native("intl.locale.baseName"),
                    };
                    p.0.borrow_mut()
                        .props
                        .insert(Rc::from(key), Slot::Accessor(Some(getter), None));
                }
                p.set_own("maximize", self.native("intl.locale.maximize"));
                p.set_own("toString", self.native("intl.locale.toString"));
            });
            let o = O::new(Kind::Plain, Some(proto));
            o.set_own("@@tag", V::str(&tag.to_string()));
            return Ok(V::Obj(o));
        }
        let first = match &a(0) {
            V::Undef => None,
            V::Str(s) => Some(s.clone()),
            other => self.iterate(other)?.first().map(|v| self.to_str(v)).transpose()?,
        };
        if let Some(locale) = first {
            if !matches!(parse_tag(&locale), Parsed::Tag(Tag { ref language, .. }) if language == "en") {
                return self.unsupported(format!("Intl.DisplayNames in {locale}"));
            }
        }
        let options = a(1);
        let option = |key: &str| -> R<Option<Rc<str>>> {
            match self.get_str(&options, key)? {
                V::Undef => Ok(None),
                v => Ok(Some(self.to_str(&v)?)),
            }
        };
        match option("type")?.as_deref() {
            Some("language") => {}
            None => return self.type_error("Required option 'type' is missing"),
            Some(other) => return self.unsupported(format!("Intl.DisplayNames of type {other}")),
        }
        if !matches!(option("style")?.as_deref(), None | Some("long")) {
            return self.unsupported("Intl.DisplayNames in a style other than long");
        }
        if !matches!(
            option("languageDisplay")?.as_deref(),
            None | Some("dialect" | "standard")
        ) {
            return self.range_error("Value of languageDisplay is out of range");
        }
        let fallback = match option("fallback")?.as_deref() {
            None | Some("code") => "code",
            Some("none") => "none",
            Some(_) => return self.range_error("Value of fallback is out of range"),
        };
        let proto = self.cached_proto("Intl.DisplayNames.prototype", |p| {
            p.set_own("of", self.native("intl.displayNames.of"));
        });
        let o = O::new(Kind::Plain, Some(proto));
        o.set_own("@@fallback", V::str(fallback));
        Ok(V::Obj(o))
    }

    /// The methods and getters of `Intl.DisplayNames` and `Intl.Locale` instances.
    pub fn intl_method(&self, name: &str, this: &V, args: &[V]) -> R<V> {
        if name.starts_with("intl.nf.") {
            return self.number_format_method(name, this, args);
        }
        if name == "intl.displayNames.of" {
            let fallback = self.get_str(this, "@@fallback")?;
            if fallback.is_nullish() {
                return self.type_error("Method Intl.DisplayNames.prototype.of called on incompatible receiver");
            }
            let code = self.to_str(&args.first().cloned().unwrap_or(V::Undef))?;
            let tag = self.tag_of(&V::Str(code.clone()))?;
            if code.contains('-') {
                return self.unsupported(format!("Intl.DisplayNames.of({code}), a tag with subtags"));
            }
            return Ok(match language_name(&code.to_ascii_lowercase()) {
                Some(n) => V::str(n),
                None if &*self.to_str(&fallback)? == "code" => V::str(&tag.to_string()),
                None => V::Undef,
            });
        }
        let text = self.get_str(this, "@@tag")?;
        if text.is_nullish() {
            return self.type_error(format!("{name} called on incompatible receiver"));
        }
        let Parsed::Tag(tag) = parse_tag_as(&self.to_str(&text)?, true) else {
            return self.type_error("incompatible receiver");
        };
        let opt = |v: &Option<String>| v.as_deref().map_or(V::Undef, V::str);
        Ok(match name {
            // As ICU answers it: an undetermined language reads as empty.
            "intl.locale.language" => V::str(if tag.language == "und" { "" } else { &tag.language }),
            "intl.locale.script" => opt(&tag.script),
            "intl.locale.region" => opt(&tag.region),
            "intl.locale.baseName" | "intl.locale.toString" => V::str(&tag.to_string()),
            "intl.locale.maximize" => match maximize(&tag) {
                Some(m) => self.construct_intl("Intl.Locale", &[V::str(&m.to_string())])?,
                None => return self.unsupported("maximize() of this undetermined language"),
            },
            _ => return self.unsupported(format!("{name}()")),
        })
    }
}
