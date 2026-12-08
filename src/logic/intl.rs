//! Language tags: `Intl.getCanonicalLocales`, `Intl.DisplayNames` (languages, in English), `Intl.Locale`, and the
//! dispatch of the methods of `Intl` instances.

use super::interp::{Interp, R};
use super::value::V;
use crate::logic::jstr::Str;

use super::interp::Ctl;
use super::intl_data::{
    ALIASES, ALIASES_IN_TAG, LIKELY, NAMES, REGION_ALIASES, REGION_SCRIPT, SCRIPT_REGION, UND_REGION, UND_SCRIPT,
};
use super::value::{IntlState, Kind, O};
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
            return Ok(self.intl_object("Intl.Locale", "Intl.Locale.prototype", tag.to_string()));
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
        let option = |key: &str| -> R<Option<Str>> {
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
        Ok(V::Obj(O::new(
            Kind::Intl(IntlState::new("Intl.DisplayNames", fallback)),
            Some(proto),
        )))
    }

    /// A new object of an `Intl` service: its prototype and its resolved state, kept where no script reaches it.
    pub(super) fn intl_object(&self, service: &'static str, proto: &'static str, state: impl Into<Str>) -> V {
        let proto = self.native(proto).obj().cloned();
        V::Obj(O::new(Kind::Intl(IntlState::new(service, state)), proto))
    }

    /// The state of `this` when a constructor of `service` made it, or the TypeError V8 throws for another receiver.
    pub(super) fn intl_state(&self, this: &V, service: &'static str, method: &str) -> R<Rc<IntlState>> {
        match this.obj().and_then(|o| o.intl(service)) {
            Some(s) => Ok(s),
            None => self.type_error(format!(
                "Method {service}.prototype.{method} called on incompatible receiver {}",
                self.describe(this)
            )),
        }
    }

    /// The bound `format` function of an `Intl` object: made the first time it is read, the same one after.
    pub(super) fn intl_bound_format(&self, this: &V, state: &IntlState, native: &'static str) -> V {
        state
            .format
            .borrow_mut()
            .get_or_insert_with(|| V::Obj(O::new(Kind::Native(native, Some(this.clone())), None)))
            .clone()
    }

    /// `String.prototype.localeCompare`, as ICU's root collation orders text, which English does not tailor: for
    /// printable ASCII in English or the default locale, without options. Anything else is refused by name rather
    /// than ordered differently.
    pub fn locale_compare(&self, a: &str, b: &str, locales: &V, options: &V) -> R<V> {
        if !matches!(options, V::Undef) {
            return self.unsupported("String.prototype.localeCompare with options");
        }
        let first = match locales {
            V::Undef => None,
            V::Str(s) => Some(s.clone()),
            other => self.iterate(other)?.first().map(|v| self.to_str(v)).transpose()?,
        };
        if let Some(locale) = first {
            let english = matches!(parse_tag(&locale), Parsed::Tag(ref t) if t.language == "en")
                && !locale.to_ascii_lowercase().contains("-u-");
            if !english {
                return self.unsupported(format!("String.prototype.localeCompare in {locale}"));
            }
        }
        // The same text is equal under every collation.
        if a == b {
            return Ok(V::Num(0.0));
        }
        match root_compare(a, b) {
            Some(o) => Ok(V::Num(match o {
                std::cmp::Ordering::Less => -1.0,
                std::cmp::Ordering::Equal => 0.0,
                std::cmp::Ordering::Greater => 1.0,
            })),
            None => self.unsupported("String.prototype.localeCompare of text that is not printable ASCII"),
        }
    }

    /// The methods and getters of `Intl.DisplayNames` and `Intl.Locale` instances.
    pub fn intl_method(&self, name: &str, this: &V, args: &[V]) -> R<V> {
        if name.starts_with("intl.nf.") {
            return self.number_format_method(name, this, args);
        }
        if name.starts_with("intl.dtf.") {
            return self.date_format_method(name, this, args);
        }
        if name.starts_with("intl.pr.") {
            return self.plural_rules_method(name, this, args);
        }
        if name.starts_with("intl.rtf.") {
            return self.relative_time_method(name, this, args);
        }
        if name.starts_with("intl.lf.") {
            return self.list_format_method(name, this, args);
        }
        if name == "intl.displayNames.of" {
            let Some(state) = this.obj().and_then(|o| o.intl("Intl.DisplayNames")) else {
                return self.type_error("Method Intl.DisplayNames.prototype.of called on incompatible receiver");
            };
            let code = self.to_str(&args.first().cloned().unwrap_or(V::Undef))?;
            let tag = self.tag_of(&V::Str(code.clone()))?;
            if code.contains('-') {
                return self.unsupported(format!("Intl.DisplayNames.of({code}), a tag with subtags"));
            }
            return Ok(match language_name(&code.to_ascii_lowercase()) {
                Some(n) => V::str(n),
                None if &*state.state == "code" => V::str(&tag.to_string()),
                None => V::Undef,
            });
        }
        let Some(state) = this.obj().and_then(|o| o.intl("Intl.Locale")) else {
            return self.type_error(format!("{name} called on incompatible receiver"));
        };
        let Parsed::Tag(tag) = parse_tag_as(&state.state, true) else {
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

/// Printable ASCII in the order of the CLDR root collation (ICU 78.3), one group per primary weight: a letter and
/// its capital differ only at the third level, where the small letter comes first.
const ROOT_ASCII: [&str; 69] = [
    " ", "_", "-", ",", ";", ":", "!", "?", ".", "'", "\"", "(", ")", "[", "]", "{", "}", "@", "*", "/", "\\", "&",
    "#", "%", "`", "^", "+", "<", "=", ">", "|", "~", "$", "0", "1", "2", "3", "4", "5", "6", "7", "8", "9", "aA",
    "bB", "cC", "dD", "eE", "fF", "gG", "hH", "iI", "jJ", "kK", "lL", "mM", "nN", "oO", "pP", "qQ", "rR", "sS", "tT",
    "uU", "vV", "wW", "xX", "yY", "zZ",
];

/// Two printable ASCII strings compared as the root collation compares them at its default strength: by primary
/// weights over the whole string, then by case. `None` for any other character.
fn root_compare(a: &str, b: &str) -> Option<std::cmp::Ordering> {
    fn weights(s: &str) -> Option<(Vec<u8>, Vec<bool>)> {
        let mut primary = Vec::with_capacity(s.len());
        let mut upper = Vec::with_capacity(s.len());
        for c in s.chars() {
            let p = ROOT_ASCII.iter().position(|g| g.contains(c))?;
            primary.push(p as u8);
            upper.push(c.is_ascii_uppercase());
        }
        Some((primary, upper))
    }
    let (pa, ua) = weights(a)?;
    let (pb, ub) = weights(b)?;
    Some(pa.cmp(&pb).then(ua.cmp(&ub)))
}
