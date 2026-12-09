//! `Intl.DateTimeFormat` and `Date.prototype.toLocaleString`, `toLocaleDateString`, `toLocaleTimeString`: options
//! read and checked as V8 reads them (`JSDateTimeFormat::CreateDateTimeFormat`), patterns chosen and written by
//! `intl_date`. What it cannot write as Node does is reported as not translatable rather than written differently.

use super::interp::{Ctl, Interp, R};
use super::intl::{invalid_tag_message, parse_tag, Parsed};
use super::intl_date::{self as engine, Calendar, Moment, Part, Writer};
use super::intl_interval;
use super::intl_number as numbers;
use super::intl_tz::{self as tz, Tz};
use super::intl_zone;
use super::value::{Kind, O, V};
use crate::logic::jstr::Str;

/// A formatter as it is kept on its object.
pub struct Resolved {
    pub locale: String,
    pub data: &'static str,
    pub calendar: Calendar,
    pub numbering: String,
    pub zone: Tz,
    pub pattern: String,
    pub hour_cycle: &'static str,
    pub date_style: &'static str,
    pub time_style: &'static str,
    pub overrides: String,
}

const SEP: char = '\u{1}';

impl Resolved {
    fn encode(&self) -> String {
        [
            self.locale.as_str(),
            self.data,
            self.calendar.name(),
            &self.numbering,
            &self.zone.id(),
            &self.pattern,
            self.hour_cycle,
            self.date_style,
            self.time_style,
            &self.overrides,
        ]
        .join(&SEP.to_string())
    }

    fn decode(text: &str) -> Option<Resolved> {
        let p: Vec<&str> = text.split(SEP).collect();
        let data = numbers::resolve(p.get(1)?)?;
        let calendar = match *p.get(2)? {
            "buddhist" => Calendar::Buddhist,
            "persian" => Calendar::Persian,
            _ => Calendar::Gregorian,
        };
        let zone = match tz::parse(p.get(4)?) {
            Some(z) => z,
            None => {
                let id = p.get(4)?;
                let m = id.strip_prefix("GMT").filter(|r| !r.is_empty());
                match m {
                    Some(r) => tz::parse(r)?,
                    None if *id == "GMT" => Tz::Fixed(0),
                    None => return None,
                }
            }
        };
        let st = |s: &str| -> &'static str {
            match s {
                "h11" => "h11",
                "h12" => "h12",
                "h23" => "h23",
                "h24" => "h24",
                "full" => "full",
                "long" => "long",
                "medium" => "medium",
                "short" => "short",
                _ => "",
            }
        };
        Some(Resolved {
            locale: p.first()?.to_string(),
            data,
            calendar,
            numbering: p.get(3)?.to_string(),
            zone,
            pattern: p.get(5)?.to_string(),
            hour_cycle: st(p.get(6)?),
            date_style: st(p.get(7)?),
            time_style: st(p.get(8)?),
            overrides: p.get(9)?.to_string(),
        })
    }
}

/// Which arguments a `Date` method asks of the formatter.
#[derive(Clone, Copy, PartialEq)]
pub enum Need {
    Any,
    Date,
    Time,
}

#[derive(Clone, Copy, PartialEq)]
pub enum Defaults {
    Date,
    Time,
    All,
}

/// A requested locale: its tag, its Unicode extension keywords and its private use subtags (`-x-…`, which no
/// service reads but `supportedLocalesOf` gives back).
pub(super) struct Requested {
    pub tag: String,
    keywords: Vec<(String, String)>,
    private: String,
}

impl Requested {
    /// The value of a Unicode extension keyword the tag has.
    pub fn keyword(&self, key: &str) -> Option<String> {
        self.keywords.iter().find(|(k, _)| k == key).map(|(_, v)| v.clone())
    }

    pub fn text(&self) -> String {
        let mut s = self.tag.clone();
        if !self.keywords.is_empty() {
            s.push_str("-u");
            for (k, v) in &self.keywords {
                s.push('-');
                s.push_str(k);
                if !v.is_empty() && v != "true" {
                    s.push('-');
                    s.push_str(v);
                }
            }
        }
        s.push_str(&self.private);
        s
    }
}

const CALENDARS: &[&str] = &[
    "buddhist",
    "chinese",
    "coptic",
    "dangi",
    "ethioaa",
    "ethiopic",
    "gregory",
    "hebrew",
    "indian",
    "islamic",
    "islamic-civil",
    "islamic-rgsa",
    "islamic-tbla",
    "islamic-umalqura",
    "iso8601",
    "japanese",
    "persian",
    "roc",
];

fn well_formed_type(s: &str) -> bool {
    !s.is_empty()
        && s.split('-')
            .all(|p| (3..=8).contains(&p.len()) && p.bytes().all(|b| b.is_ascii_alphanumeric()))
}

/// The pattern items of V8's `GetPatternItems`, in order: property, values, and the skeleton of each value.
const ITEMS: &[(&str, &[(&str, &str)])] = &[
    ("weekday", &[("narrow", "EEEEE"), ("long", "EEEE"), ("short", "EEE")]),
    ("era", &[("narrow", "GGGGG"), ("long", "GGGG"), ("short", "GGG")]),
    ("year", &[("2-digit", "yy"), ("numeric", "y")]),
    (
        "month",
        &[
            ("narrow", "MMMMM"),
            ("long", "MMMM"),
            ("short", "MMM"),
            ("2-digit", "MM"),
            ("numeric", "M"),
        ],
    ),
    ("day", &[("2-digit", "dd"), ("numeric", "d")]),
    ("dayPeriod", &[("narrow", "BBBBB"), ("long", "BBBB"), ("short", "B")]),
    ("hour", &[("2-digit", "jj"), ("numeric", "j")]),
    ("minute", &[("2-digit", "mm"), ("numeric", "m")]),
    ("second", &[("2-digit", "ss"), ("numeric", "s")]),
    (
        "timeZoneName",
        &[
            ("long", "zzzz"),
            ("short", "z"),
            ("longOffset", "OOOO"),
            ("shortOffset", "O"),
            ("longGeneric", "vvvv"),
            ("shortGeneric", "v"),
        ],
    ),
];

/// What `resolvedOptions` reads back from a pattern: V8's pattern pairs, longer first.
const READ_BACK: &[(&str, &[(&str, &str)])] = &[
    (
        "weekday",
        &[
            ("EEEEE", "narrow"),
            ("EEEE", "long"),
            ("EEE", "short"),
            ("ccccc", "narrow"),
            ("cccc", "long"),
            ("ccc", "short"),
        ],
    ),
    ("era", &[("GGGGG", "narrow"), ("GGGG", "long"), ("GGG", "short")]),
    ("year", &[("yy", "2-digit"), ("y", "numeric")]),
    (
        "month",
        &[
            ("MMMMM", "narrow"),
            ("MMMM", "long"),
            ("MMM", "short"),
            ("MM", "2-digit"),
            ("M", "numeric"),
            ("LLLLL", "narrow"),
            ("LLLL", "long"),
            ("LLL", "short"),
            ("LL", "2-digit"),
            ("L", "numeric"),
        ],
    ),
    ("day", &[("dd", "2-digit"), ("d", "numeric")]),
    (
        "dayPeriod",
        &[
            ("BBBBB", "narrow"),
            ("bbbbb", "narrow"),
            ("BBBB", "long"),
            ("bbbb", "long"),
            ("B", "short"),
            ("b", "short"),
        ],
    ),
    (
        "hour",
        &[
            ("HH", "2-digit"),
            ("H", "numeric"),
            ("hh", "2-digit"),
            ("h", "numeric"),
            ("kk", "2-digit"),
            ("k", "numeric"),
            ("KK", "2-digit"),
            ("K", "numeric"),
        ],
    ),
    ("minute", &[("mm", "2-digit"), ("m", "numeric")]),
    ("second", &[("ss", "2-digit"), ("s", "numeric")]),
    (
        "timeZoneName",
        &[
            ("zzzz", "long"),
            ("z", "short"),
            ("OOOO", "longOffset"),
            ("O", "shortOffset"),
            ("vvvv", "longGeneric"),
            ("v", "shortGeneric"),
        ],
    ),
];

fn hour_cycle_char(hc: &str) -> Option<char> {
    match hc {
        "h11" => Some('K'),
        "h12" => Some('h'),
        "h23" => Some('H'),
        "h24" => Some('k'),
        _ => None,
    }
}

fn hour_cycle_of_char(c: char) -> &'static str {
    match c {
        'K' => "h11",
        'h' => "h12",
        'H' => "h23",
        'k' => "h24",
        _ => "",
    }
}

/// `ReplaceHourCycleInPattern`.
fn replace_hour_cycle(pattern: &str, hc: &str) -> String {
    let Some(to) = hour_cycle_char(hc) else {
        return pattern.to_string();
    };
    let mut out = String::new();
    let mut replace = true;
    let mut last = '\0';
    for ch in pattern.chars() {
        match ch {
            '\'' => {
                replace = !replace;
                out.push(ch);
            }
            'H' | 'h' | 'K' | 'k' => {
                if replace && last == 'd' {
                    out.push(' ');
                }
                out.push(if replace { to } else { ch });
            }
            _ => out.push(ch),
        }
        last = ch;
    }
    out
}

/// `HourCycleFromPattern`.
fn hour_cycle_from_pattern(pattern: &str) -> &'static str {
    let mut quoted = false;
    for ch in pattern.chars() {
        match ch {
            '\'' => quoted = !quoted,
            'K' | 'h' | 'H' | 'k' if !quoted => return hour_cycle_of_char(ch),
            _ => {}
        }
    }
    ""
}

/// `ReplaceSkeleton`: the hour characters of a skeleton set to the cycle, day periods dropped.
fn replace_skeleton(skeleton: &str, hc: &str) -> String {
    let to = hour_cycle_char(hc).unwrap_or('H');
    skeleton
        .chars()
        .filter(|c| !matches!(c, 'a' | 'b' | 'B'))
        .map(|c| if matches!(c, 'h' | 'H' | 'K' | 'k') { to } else { c })
        .collect()
}

fn style_index(s: &str) -> usize {
    match s {
        "full" => 0,
        "long" => 1,
        "medium" => 2,
        _ => 3,
    }
}

impl Interp<'_> {
    fn dtf_range_error<T>(&self, message: &str) -> R<T> {
        Err(Ctl::Throw(self.error("RangeError", message)))
    }

    pub(super) fn dtf_option(&self, options: &V, key: &str, allowed: &[&str], service: &str) -> R<Option<Str>> {
        let value = self.get_str(options, key)?;
        if matches!(value, V::Undef) {
            return Ok(None);
        }
        let text = self.to_str(&value)?;
        if !allowed.is_empty() && !allowed.contains(&&*text) {
            return self.dtf_range_error(&format!(
                "Value {text} out of range for {service} options property {key}"
            ));
        }
        Ok(Some(text))
    }

    /// `CanonicalizeLocaleList`, keeping each tag's Unicode extension keywords.
    pub(super) fn dtf_requested(&self, locales: &V) -> R<Vec<Requested>> {
        // `CanonicalizeLocaleList`: a string or an `Intl.Locale` is one locale; anything else is read as an
        // array-like object, so a number or a boolean asks for none.
        let items = match locales {
            V::Undef => vec![],
            V::Null => return self.type_error("Cannot convert undefined or null to object"),
            V::Str(_) => vec![locales.clone()],
            V::Obj(o) if o.intl("Intl.Locale").is_some() => vec![locales.clone()],
            V::Obj(_) => {
                let len = self.to_num(&self.get_str(locales, "length")?)?;
                let len = if len.is_nan() || len <= 0.0 { 0.0 } else { len.trunc() };
                if len > (1u64 << 32) as f64 {
                    return self.unsupported("a list of more than 2³² locales");
                }
                // As `Array.from`: the list is charged to the render before it is read, however long the length
                // says it is, so a forged length stops at the render's budget instead of looping for ever.
                self.charge((len as usize).saturating_mul(std::mem::size_of::<V>()))?;
                let mut items = Vec::new();
                for k in 0..len as u64 {
                    let key = k.to_string();
                    if self.has_prop(locales, &key)? {
                        items.push(self.get_str(locales, &key)?);
                    }
                }
                items
            }
            _ => vec![],
        };
        let mut out: Vec<Requested> = Vec::new();
        for item in &items {
            if !matches!(item, V::Str(_) | V::Obj(_)) {
                return self.type_error("Language ID should be string or object.");
            }
            let text = self.to_str(item)?;
            let lower_all = text.to_ascii_lowercase();
            // Private use subtags, after a tag that is not one: kept as they are, lower case.
            let private_at = lower_all
                .find("-x-")
                .filter(|i| *i > 0 && !lower_all[..*i].split('-').any(|p| p.len() == 1 && p != "u"));
            let (text, private) = match private_at {
                Some(i) => (Str::from(&text[..i]), lower_all[i..].to_string()),
                None => (text, String::new()),
            };
            let lower = text.to_ascii_lowercase();
            let (base, ext) = match lower.find("-u-") {
                Some(i) if !lower[..i].split('-').any(|p| p.len() == 1) => (&text[..i], Some(&lower[i + 3..])),
                _ => (&*text, None),
            };
            let mut tag = match parse_tag(base) {
                Parsed::Tag(t) => t.to_string(),
                Parsed::Invalid => return self.dtf_range_error(&invalid_tag_message(&text)),
                Parsed::Extension => return self.unsupported(format!("the locale {text}, which has an extension")),
            };
            let mut keywords: Vec<(String, String)> = Vec::new();
            if let Some(ext) = ext {
                let parts: Vec<&str> = ext.split('-').collect();
                if parts.iter().any(|p| p.is_empty() || p.len() > 8) {
                    return self.dtf_range_error(&format!("Invalid language tag: {}", text.to_ascii_lowercase()));
                }
                if parts.iter().any(|p| p.len() == 1) {
                    // The singleton after `-u-`: an empty `u` extension, a second `u`, or what follows ill-formed.
                    let at = parts.iter().position(|p| p.len() == 1).unwrap_or(0);
                    let after_u = &parts[at..];
                    if at == 0 || after_u.first() == Some(&"u") || !super::intl::valid_extensions(after_u) {
                        return self.dtf_range_error(&invalid_tag_message(&text));
                    }
                    return self.unsupported(format!("the locale {text}, which has an extension"));
                }
                let mut i = 0;
                if parts.first().is_some_and(|p| p.len() != 2) {
                    return self.unsupported(format!("the locale {text}, which has Unicode attributes"));
                }
                while i < parts.len() {
                    let key = parts[i];
                    let mut j = i + 1;
                    while j < parts.len() && parts[j].len() != 2 {
                        j += 1;
                    }
                    let value = parts[i + 1..j].join("-");
                    if !keywords.iter().any(|(k, _)| k == key) {
                        keywords.push((key.to_string(), if value == "true" { String::new() } else { value }));
                    }
                    i = j;
                }
            }
            // The POSIX variant is the `va` keyword (`en-US-POSIX` is `en-US-u-va-posix`).
            if tag.len() > 6 && tag[tag.len() - 6..].eq_ignore_ascii_case("-posix") {
                tag.truncate(tag.len() - 6);
                if !keywords.iter().any(|(k, _)| k == "va") {
                    keywords.push(("va".into(), "posix".into()));
                }
            }
            keywords.sort();
            let r = Requested { tag, keywords, private };
            if !out.iter().any(|o| o.text() == r.text()) {
                out.push(r);
            }
        }
        Ok(out)
    }

    /// `Intl.DateTimeFormat.supportedLocalesOf(locales, options)`.
    pub fn dtf_supported_locales(&self, locales: &V, options: &V) -> R<V> {
        let requested = self.dtf_requested(locales)?;
        // `CoerceOptionsToObject`: `undefined` is no options, `null` cannot be an object.
        if matches!(options, V::Null) {
            return self.type_error("Intl.DateTimeFormat.supportedLocalesOf called on null or undefined");
        }
        if !options.is_nullish() {
            self.dtf_option(options, "localeMatcher", &["lookup", "best fit"], "Intl.DateTimeFormat")?;
        }
        let found = requested
            .iter()
            .filter(|r| numbers::resolve(&r.tag).is_some())
            .map(|r| V::str(&r.text()))
            .collect();
        Ok(self.array(found))
    }

    /// `JSDateTimeFormat::CreateDateTimeFormat`.
    pub fn dtf_resolve(&self, locales: &V, options: &V, need: Need, defaults: Defaults, service: &str) -> R<Resolved> {
        let requested = self.dtf_requested(locales)?;
        let options = match options {
            V::Undef => {
                let o = O::new(Kind::Plain, None);
                o.0.borrow_mut().set_bare(true);
                V::Obj(o)
            }
            V::Null => return self.type_error("Cannot convert undefined or null to object"),
            V::Obj(_) => options.clone(),
            other => V::Obj(self.to_object(other)?),
        };
        let none: &[&str] = &[];
        self.dtf_option(&options, "localeMatcher", &["lookup", "best fit"], service)?;
        let calendar_option = self.dtf_option(&options, "calendar", none, service)?;
        if let Some(c) = &calendar_option {
            if !well_formed_type(c) {
                return self.dtf_range_error(&format!("Invalid calendar : {c}"));
            }
        }
        let numbering_option = self.dtf_option(&options, "numberingSystem", none, service)?;
        if let Some(n) = &numbering_option {
            if !well_formed_type(n) {
                return self.dtf_range_error(&format!("Invalid numberingSystem : {n}"));
            }
        }
        let hour12 = match self.get_str(&options, "hour12")? {
            V::Undef => None,
            v => Some(v.truthy()),
        };
        let mut hour_cycle_option = self
            .dtf_option(&options, "hourCycle", &["h11", "h12", "h23", "h24"], service)?
            .map(|s| hour_cycle_of_char(hour_cycle_char(&s).unwrap_or('H')));
        if hour12.is_some() {
            hour_cycle_option = None;
        }
        // ResolveLocale: the first requested locale with data, and its relevant keywords that are valid.
        let (data, keywords) = requested
            .iter()
            .find_map(|r| numbers::resolve(&r.tag).map(|d| (d, r.keywords.clone())))
            .unwrap_or(("en-US", Vec::new()));
        let mut ext: Vec<(String, String)> = Vec::new();
        for (k, v) in keywords {
            let ok = match k.as_str() {
                "ca" => CALENDARS.contains(&v.as_str()),
                "nu" => numbers::is_numbering_system(&v),
                "hc" => hour_cycle_char(&v).is_some(),
                _ => false,
            };
            if ok {
                ext.push((k, v));
            }
        }
        let ext_value =
            |ext: &Vec<(String, String)>, k: &str| ext.iter().find(|(key, _)| key == k).map(|(_, v)| v.clone());
        let mut resolved_ext = ext.clone();
        if let Some(c) = &calendar_option {
            if ext_value(&ext, "ca").is_some_and(|v| *v != **c) {
                resolved_ext.retain(|(k, _)| k != "ca");
            }
        }
        if let Some(n) = &numbering_option {
            if ext_value(&ext, "nu").is_some_and(|v| *v != **n) {
                resolved_ext.retain(|(k, _)| k != "nu");
            }
        }
        let mut calendar_name = ext_value(&ext, "ca");
        if let Some(c) = &calendar_option {
            if CALENDARS.contains(&&**c) {
                calendar_name = Some(c.to_string());
            }
        }
        // A calendar that is neither Gregorian nor the locale's own is refused, but only once every option has been
        // read and checked as V8 checks them, so a wrong option still throws what it throws in Node.
        let mut refused_calendar = None;
        let calendar = match calendar_name.as_deref() {
            None => engine::default_calendar(data),
            Some("gregory") => Calendar::Gregorian,
            Some(c) if c == engine::default_calendar(data).name() => engine::default_calendar(data),
            Some(c) => {
                refused_calendar = Some(c.to_string());
                Calendar::Gregorian
            }
        };
        // An option replaces the keyword; one that is not a numbering system leaves the locale's default.
        let numbering = match &numbering_option {
            Some(n) => Some(n.to_string()).filter(|n| numbers::is_numbering_system(n)),
            None => ext_value(&ext, "nu"),
        };
        let loc = engine::locale(data, calendar);
        let numbering = numbering.unwrap_or_else(|| loc.numbering.to_string());
        if numbering != "latn" && numbers::digits_of(&numbering).is_none() {
            return self.unsupported(format!("Intl.DateTimeFormat with the numbering system {numbering}"));
        }
        let hc_ext = ext_value(&ext, "hc");
        let hc_ext_char = hc_ext.as_deref().and_then(hour_cycle_char);
        let generator = engine::generator(&loc, hc_ext_char, true);
        let hc_default = hour_cycle_of_char(generator.default_hour());
        let mut hc: &'static str = match hour_cycle_option {
            None => hc_ext
                .as_deref()
                .map_or("", |v| hour_cycle_of_char(hour_cycle_char(v).unwrap_or('H'))),
            Some(h) => h,
        };
        match hour12 {
            Some(true) => {
                hc = if hc_default == "h11" || hc_default == "h12" {
                    hc_default
                } else if data.split('-').any(|p| p == "JP") {
                    "h11"
                } else {
                    "h12"
                }
            }
            Some(false) => {
                hc = if hc_default == "h23" || hc_default == "h24" {
                    hc_default
                } else {
                    "h23"
                }
            }
            None => {
                if hc.is_empty() {
                    hc = hc_default;
                }
            }
        }
        let zone = match self.get_str(&options, "timeZone")? {
            V::Undef => Tz::utc(),
            v => {
                let text = self.to_str(&v)?;
                match tz::parse(&text) {
                    Some(z) => z,
                    None => return self.dtf_range_error(&format!("Invalid time zone specified: {text}")),
                }
            }
        };
        let mut explicit = false;
        let mut date_fields = false;
        let mut time_fields = false;
        let mut has_hour = false;
        let mut skeleton = String::new();
        for (prop, values) in ITEMS {
            if *prop == "timeZoneName" {
                let fsd = match self.get_str(&options, "fractionalSecondDigits")? {
                    V::Undef => 0,
                    v => {
                        let n = self.to_num(&v)?;
                        if n.is_nan() || !(1.0..=3.0).contains(&n) {
                            return self.dtf_range_error("fractionalSecondDigits value is out of range.");
                        }
                        n.floor() as usize
                    }
                };
                if fsd > 0 {
                    explicit = true;
                    time_fields = true;
                }
                for _ in 0..fsd {
                    skeleton.push('S');
                }
            }
            let allowed: Vec<&str> = values.iter().map(|(v, _)| *v).collect();
            if let Some(value) = self.dtf_option(&options, prop, &allowed, service)? {
                let mut skel = values
                    .iter()
                    .find(|(v, _)| *v == &*value)
                    .map_or("", |(_, s)| *s)
                    .to_string();
                if *prop == "hour" {
                    has_hour = true;
                    if let Some(c) = hour_cycle_char(hc) {
                        skel = skel.replace('j', &c.to_string());
                    }
                }
                skeleton.push_str(&skel);
                explicit = true;
                match *prop {
                    "weekday" | "year" | "month" | "day" => date_fields = true,
                    "dayPeriod" | "hour" | "minute" | "second" => time_fields = true,
                    _ => {}
                }
            }
        }
        self.dtf_option(&options, "formatMatcher", &["basic", "best fit"], service)?;
        let styles = ["full", "long", "medium", "short"];
        let st = |s: Option<Str>| -> &'static str {
            s.and_then(|s| styles.iter().find(|x| **x == &*s).copied())
                .unwrap_or("")
        };
        let date_style = st(self.dtf_option(&options, "dateStyle", &styles, service)?);
        let time_style = st(self.dtf_option(&options, "timeStyle", &styles, service)?);
        let mut dtf_hc: &'static str = if time_style.is_empty() { "" } else { hc };
        let mut overrides = String::new();
        let pattern = if !date_style.is_empty() || !time_style.is_empty() {
            if explicit {
                return self.type_error("Invalid option : option");
            }
            if need == Need::Date && !time_style.is_empty() {
                return self.type_error("Invalid option : timeStyle");
            }
            if need == Need::Time && !date_style.is_empty() {
                return self.type_error("Invalid option : dateStyle");
            }
            let pat = |i: usize| loc.patterns.get(i).copied().unwrap_or(("", None));
            // With an `hc` keyword, or data that is not the locale's own, ICU makes the time pattern with the generator
            // rather than take the locale's.
            const TIME_SKELETONS: [&str; 4] = ["jmmsszzzz", "jmmssz", "jmmss", "jmm"];
            let time = |s: &str| -> (String, Option<&'static str>) {
                match hc_ext_char.or(loc.synthesize_time.then(|| generator.default_hour())) {
                    Some(h) => {
                        let g = engine::generator(&loc, Some(h), false);
                        (g.best_pattern(TIME_SKELETONS[style_index(s)], false), None)
                    }
                    None => {
                        let (p, o) = pat(style_index(s));
                        (p.to_string(), o)
                    }
                }
            };
            let (pattern, ov): (String, Option<&'static str>) = if date_style.is_empty() {
                time(time_style)
            } else if time_style.is_empty() {
                let (p, o) = pat(4 + style_index(date_style));
                (p.to_string(), o)
            } else {
                let (t, tov) = time(time_style);
                let (d, dov) = pat(4 + style_index(date_style));
                let glue = if loc.at_time.len() >= 4 {
                    loc.at_time[style_index(date_style)]
                } else if loc.patterns.len() >= 13 {
                    loc.patterns[9 + style_index(date_style)].0
                } else {
                    loc.patterns.get(8).map_or("{1} {0}", |p| p.0)
                };
                (engine::simple_format(glue, &[&t, d]), dov.or(tov))
            };
            let pattern = pattern.as_str();
            if let Some(o) = ov {
                overrides = o.to_string();
            }
            if time_style.is_empty() || dtf_hc == hour_cycle_from_pattern(pattern) {
                pattern.to_string()
            } else {
                overrides.clear();
                let skeleton = replace_skeleton(&engine::skeleton_of(pattern), dtf_hc);
                replace_hour_cycle(&generator.best_pattern(&skeleton, true), dtf_hc)
            }
        } else {
            let mut need_defaults = true;
            if need == Need::Date || need == Need::Any {
                need_defaults &= !date_fields;
            }
            if need == Need::Time || need == Need::Any {
                need_defaults &= !time_fields;
            }
            if need_defaults && (defaults == Defaults::Date || defaults == Defaults::All) {
                skeleton.push_str("yMd");
            }
            if need_defaults && (defaults == Defaults::Time || defaults == Defaults::All) {
                skeleton.push_str(match hc {
                    "h12" => "hms",
                    "h11" => "Kms",
                    "h24" => "kms",
                    _ => "Hms",
                });
            }
            dtf_hc = if has_hour { hc } else { "" };
            replace_hour_cycle(&generator.best_pattern(&skeleton, true), dtf_hc)
        };
        if hour12.is_some() || hour_cycle_option.is_some() {
            if let Some(v) = &hc_ext {
                if hour_cycle_of_char(hour_cycle_char(v).unwrap_or('H')) != dtf_hc {
                    resolved_ext.retain(|(k, _)| k != "hc");
                }
            }
        }
        let locale = Requested {
            tag: data.to_string(),
            keywords: resolved_ext,
            private: String::new(),
        }
        .text();
        if let Some(c) = refused_calendar {
            return self.unsupported(format!("Intl.DateTimeFormat with the {c} calendar"));
        }
        Ok(Resolved {
            locale,
            data,
            calendar,
            numbering,
            zone,
            pattern,
            hour_cycle: dtf_hc,
            date_style,
            time_style,
            overrides,
        })
    }

    /// `new Intl.DateTimeFormat(locales, options)`, and the same called without `new`.
    pub fn construct_date_format(&self, args: &[V]) -> R<V> {
        let a = |i: usize| args.get(i).cloned().unwrap_or(V::Undef);
        let r = self.dtf_resolve(&a(0), &a(1), Need::Any, Defaults::Date, "Intl.DateTimeFormat")?;
        Ok(self.intl_object("Intl.DateTimeFormat", "Intl.DateTimeFormat.prototype", r.encode()))
    }

    fn dtf_of(&self, this: &V, method: &str) -> R<Resolved> {
        let state = self.intl_state(this, "Intl.DateTimeFormat", method)?;
        match Resolved::decode(&state.state) {
            Some(r) => Ok(r),
            None => self.type_error("incompatible receiver"),
        }
    }

    /// The moment a value stands for: `undefined` is now, anything else a time value.
    fn dtf_time(&self, value: &V) -> R<f64> {
        let x = match value {
            V::Undef => self.now.get(),
            v => self.to_num(v)?,
        };
        if !x.is_finite() || x.abs() > 8.64e15 {
            return self.dtf_range_error("Invalid time value");
        }
        Ok(x.trunc() + 0.0)
    }

    pub fn dtf_parts(&self, r: &Resolved, t: f64) -> R<Vec<Part>> {
        let loc = engine::locale(r.data, r.calendar);
        let m = match engine::moment(r.calendar, &r.zone, t) {
            Ok(m) => m,
            Err(what) => return self.unsupported(format!("Intl.DateTimeFormat: {what}")),
        };
        let digits = if r.numbering == "latn" {
            None
        } else {
            numbers::digits_of(&r.numbering)
        };
        let zone_writer = |c: char, n: usize, m: &Moment| {
            intl_zone::zone_text(r.data, &r.zone, c, n, m.utc, m.offset, m.dst, digits.as_deref())
        };
        let w = Writer {
            locale: &loc,
            digits: digits.as_deref(),
            zone: &zone_writer,
        };
        match w.parts(&r.pattern, &m, &r.overrides) {
            Ok(p) => Ok(p),
            Err(what) => self.unsupported(format!("Intl.DateTimeFormat: {what}")),
        }
    }

    fn dtf_text(&self, r: &Resolved, t: f64) -> R<V> {
        let parts = self.dtf_parts(r, t)?;
        let s: String = parts.iter().map(|p| p.text.as_str()).collect();
        // V8's `format` (not `formatToParts` or `formatRange`) writes ICU's narrow no-break space as a plain one.
        let s = s.replace('\u{202f}', " ");
        self.string_size(s.len())?;
        Ok(V::Str(Str::from(s)))
    }

    /// `Date.prototype.toLocaleString` and its date and time forms, for a time value.
    pub fn date_to_locale(&self, t: f64, method: &str, locales: &V, options: &V) -> R<V> {
        if t.is_nan() {
            return Ok(V::str("Invalid Date"));
        }
        let (need, defaults, service) = match method {
            "d.toLocaleDateString" => (Need::Date, Defaults::Date, "Date.prototype.toLocaleDateString"),
            "d.toLocaleTimeString" => (Need::Time, Defaults::Time, "Date.prototype.toLocaleTimeString"),
            _ => (Need::Any, Defaults::All, "Date.prototype.toLocaleString"),
        };
        let r = self.dtf_resolve(locales, options, need, defaults, service)?;
        self.dtf_text(&r, t)
    }

    /// The methods and getters of `Intl.DateTimeFormat` instances.
    pub fn date_format_method(&self, name: &str, this: &V, args: &[V]) -> R<V> {
        let a = |i: usize| args.get(i).cloned().unwrap_or(V::Undef);
        match name {
            "intl.dtf.format.get" => {
                let state = self.intl_state(this, "Intl.DateTimeFormat", "format")?;
                Ok(self.intl_bound_format(this, &state, "intl.dtf.format"))
            }
            "intl.dtf.format" => {
                let r = self.dtf_of(this, "format")?;
                let t = self.dtf_time(&a(0))?;
                self.dtf_text(&r, t)
            }
            "intl.dtf.formatToParts" => {
                let r = self.dtf_of(this, "formatToParts")?;
                let t = self.dtf_time(&a(0))?;
                let parts = self.dtf_parts(&r, t)?;
                Ok(self.parts_array(parts.iter().map(|p| (p.kind, p.text.as_str(), None)).collect()))
            }
            "intl.dtf.resolvedOptions" => {
                let r = self.dtf_of(this, "resolvedOptions")?;
                Ok(V::Obj(self.dtf_resolved_options(&r)))
            }
            "intl.dtf.formatRange" | "intl.dtf.formatRangeToParts" => {
                let method = &name[9..];
                let r = self.dtf_of(this, method)?;
                if matches!(a(0), V::Undef) || matches!(a(1), V::Undef) {
                    return self.type_error("startDate and endDate are required");
                }
                let x = self.to_num(&a(0))?;
                let y = self.to_num(&a(1))?;
                let x = self.dtf_time(&V::Num(x))?;
                let y = self.dtf_time(&V::Num(y))?;
                let parts = self.dtf_range(&r, x, y)?;
                if name == "intl.dtf.formatRange" {
                    let mut s: String = parts.iter().map(|p| p.1.as_str()).collect();
                    // Two times that write alike are formatted as one, by `format`, plain spaces and all.
                    if parts.iter().all(|p| p.2 == "shared") {
                        s = s.replace('\u{202f}', " ");
                    }
                    return Ok(V::Str(Str::from(s)));
                }
                Ok(self.parts_array(parts.iter().map(|p| (p.0, p.1.as_str(), Some(p.2))).collect()))
            }
            _ => self.unsupported(format!("Intl.DateTimeFormat.prototype.{name}")),
        }
    }

    pub fn parts_array(&self, parts: Vec<(&str, &str, Option<&str>)>) -> V {
        let items = parts
            .into_iter()
            .map(|(kind, text, source)| {
                let o = O::new(Kind::Plain, self.native("Object.prototype").obj().cloned());
                o.set_own("type", V::str(kind));
                o.set_own("value", V::str(text));
                if let Some(s) = source {
                    o.set_own("source", V::str(s));
                }
                V::Obj(o)
            })
            .collect();
        self.array(items)
    }

    fn dtf_resolved_options(&self, r: &Resolved) -> O {
        let o = O::new(Kind::Plain, self.native("Object.prototype").obj().cloned());
        o.set_own("locale", V::str(&r.locale));
        o.set_own("calendar", V::str(r.calendar.name()));
        o.set_own("numberingSystem", V::str(&r.numbering));
        o.set_own("timeZone", V::str(&r.zone.resolved()));
        if !r.hour_cycle.is_empty() {
            o.set_own("hourCycle", V::str(r.hour_cycle));
            o.set_own("hour12", V::Bool(r.hour_cycle == "h11" || r.hour_cycle == "h12"));
        }
        if r.date_style.is_empty() && r.time_style.is_empty() {
            for (prop, pairs) in READ_BACK {
                if *prop == "timeZoneName" {
                    let fsd = r.pattern.chars().filter(|c| *c == 'S').count().min(3);
                    if fsd > 0 {
                        o.set_own("fractionalSecondDigits", V::Num(fsd as f64));
                    }
                }
                if let Some((_, v)) = pairs.iter().find(|(p, _)| r.pattern.contains(p)) {
                    o.set_own(prop, V::str(v));
                }
            }
        }
        if !r.date_style.is_empty() {
            o.set_own("dateStyle", V::str(r.date_style));
        }
        if !r.time_style.is_empty() {
            o.set_own("timeStyle", V::str(r.time_style));
        }
        o
    }

    /// `formatRange`: parts with their source, as V8 reads ICU's DateIntervalFormat.
    fn dtf_range(&self, r: &Resolved, x: f64, y: f64) -> R<Vec<(&'static str, String, &'static str)>> {
        let loc = engine::locale(r.data, r.calendar);
        let gregorian = engine::locale(r.data, Calendar::Gregorian);
        let g = engine::generator(&loc, hour_cycle_char(r.hour_cycle), true);
        let info = intl_interval::info(&loc);
        let date_time = gregorian.patterns.get(8).map_or("", |p| p.0);
        let format = intl_interval::IntervalFormat::new(&engine::skeleton_of(&r.pattern), &g, &info, date_time);
        let moment = |t: f64| engine::moment(r.calendar, &r.zone, t);
        let (from, to) = match (moment(x), moment(y)) {
            (Ok(a), Ok(b)) => (a, b),
            (Err(what), _) | (_, Err(what)) => return self.unsupported(format!("Intl.DateTimeFormat: {what}")),
        };
        let digits = if r.numbering == "latn" {
            None
        } else {
            numbers::digits_of(&r.numbering)
        };
        let zone_writer = |c: char, n: usize, m: &Moment| {
            intl_zone::zone_text(r.data, &r.zone, c, n, m.utc, m.offset, m.dst, digits.as_deref())
        };
        let w = Writer {
            locale: &loc,
            digits: digits.as_deref(),
            zone: &zone_writer,
        };
        let write = |p: &str, m: &Moment| w.pieces(p, m, "");
        match format.format(&from, &to, &write) {
            Ok(Some(parts)) => Ok(parts.into_iter().map(|(p, s)| (p.kind, p.text, s)).collect()),
            Ok(None) => Ok(self
                .dtf_parts(r, x)?
                .into_iter()
                .map(|p| (p.kind, p.text, "shared"))
                .collect()),
            Err(what) => self.unsupported(format!("Intl.DateTimeFormat: {what}")),
        }
    }
}
