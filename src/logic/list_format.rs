//! `Intl.ListFormat`: options read as V8 reads them, and lists joined as ICU 78's ListFormatter joins them, with the
//! patterns of `intl_list_data` and its Spanish and Hebrew contextual forms.

use super::interp::{Interp, R};
use super::intl_list_data as data;
use super::intl_number as engine;
use super::value::{Kind, O, V};
use crate::logic::jstr::Str;
use std::collections::HashMap;
use std::sync::OnceLock;

const SERVICE: &str = "Intl.ListFormat";
const TYPES: [&str; 3] = ["conjunction", "disjunction", "unit"];
const STYLES: [&str; 3] = ["long", "short", "narrow"];

fn records() -> &'static HashMap<&'static str, Vec<&'static str>> {
    static MAP: OnceLock<HashMap<&'static str, Vec<&'static str>>> = OnceLock::new();
    MAP.get_or_init(|| {
        data::LOCALES
            .lines()
            .filter_map(|line| {
                let mut fields = line.split('\t');
                let tag = fields.next()?;
                Some((tag, fields.collect()))
            })
            .collect()
    })
}

/// The locale `Intl.ListFormat` resolves a request to: as the other services, past the few it has no data for.
fn resolve(tag: &str) -> Option<&'static str> {
    let mut key = tag;
    loop {
        let found = engine::resolve(key)?;
        if !data::UNAVAILABLE.split(' ').any(|u| u == found) {
            return Some(found);
        }
        key = &found[..found.rfind('-')?];
    }
}

/// The patterns (two, start, middle, end) of a style (`type × 3 + style`) of a locale.
fn patterns(tag: &'static str, index: usize) -> [&'static str; 4] {
    let field = records().get(tag).and_then(|f| f.get(index)).copied().unwrap_or("");
    match field {
        "" => match engine::parent_tag(tag) {
            Some(p) => patterns(p, index),
            None => ["{0}, {1}"; 4],
        },
        "=" => patterns(tag, index - 1),
        text => {
            let mut it = text.split('|');
            std::array::from_fn(|_| it.next().unwrap_or("{0}, {1}"))
        }
    }
}

/// Spanish `y`/`o` before a word that starts with the same sound, Hebrew `ו` before a word not in Hebrew script.
fn contextual(language: &str, pattern: &'static str, next: &str) -> &'static str {
    let lower: Vec<char> = next.chars().take(3).map(|c| c.to_ascii_lowercase()).collect();
    match (language, pattern) {
        ("es", "{0} y {1}") => {
            let hi = lower.len() >= 2 && lower[0] == 'h' && lower[1] == 'i' && !matches!(lower.get(2), Some('a' | 'e'));
            if hi || lower.first() == Some(&'i') {
                return "{0} e {1}";
            }
        }
        ("es", "{0} o {1}") => {
            let first = lower.first().copied();
            let eleven = next.starts_with("11") && (next.len() == 2 || next[2..].starts_with(' '));
            if matches!(first, Some('o' | '8')) || (first == Some('h') && lower.get(1) == Some(&'o')) || eleven {
                return "{0} u {1}";
            }
        }
        ("he" | "iw", "{0} \u{5d5}{1}") if next.chars().next().is_some_and(|c| !is_hebrew(c)) => {
            return "{0} \u{5d5}-{1}";
        }
        _ => {}
    }
    pattern
}

/// Whether a character has the Hebrew script property (letters, points and punctuation of the Hebrew blocks).
fn is_hebrew(c: char) -> bool {
    matches!(c as u32, 0x591..=0x5c7 | 0x5d0..=0x5ea | 0x5ef..=0x5f4 | 0xfb1d..=0xfb36 | 0xfb38..=0xfb3c | 0xfb3e
        | 0xfb40 | 0xfb41 | 0xfb43 | 0xfb44 | 0xfb46..=0xfb4f)
}

/// The list joined, as ICU builds it: parts of type `element` or `literal`.
fn join(tag: &'static str, index: usize, items: &[Str]) -> Vec<(&'static str, String)> {
    let [two, start, middle, end] = patterns(tag, index);
    let language = tag.split('-').next().unwrap_or(tag);
    let mut parts: Vec<(&'static str, String)> = Vec::new();
    let Some(first) = items.first() else {
        return parts;
    };
    parts.push(("element", first.to_string()));
    let n = items.len();
    for (i, item) in items.iter().enumerate().skip(1) {
        let pattern = if n == 2 {
            contextual(language, two, item)
        } else if i == 1 {
            start
        } else if i == n - 1 {
            contextual(language, end, item)
        } else {
            middle
        };
        let (Some(a), Some(b)) = (pattern.find("{0}"), pattern.find("{1}")) else {
            continue;
        };
        let lit = |s: &str| (!s.is_empty()).then(|| ("literal", s.to_string()));
        if a <= b {
            // prefix{0}infix{1}suffix
            if let Some(p) = lit(&pattern[..a]) {
                parts.insert(0, p);
            }
            parts.extend(lit(&pattern[a + 3..b]));
            parts.push(("element", item.to_string()));
            parts.extend(lit(&pattern[b + 3..]));
        } else {
            // prefix{1}infix{0}suffix
            let mut front = Vec::new();
            front.extend(lit(&pattern[..b]));
            front.push(("element", item.to_string()));
            front.extend(lit(&pattern[b + 3..a]));
            parts.splice(0..0, front);
            parts.extend(lit(&pattern[a + 3..]));
        }
    }
    // Neighbouring literals are one part.
    let mut merged: Vec<(&'static str, String)> = Vec::new();
    for (kind, text) in parts {
        match merged.last_mut() {
            Some((k, t)) if *k == "literal" && kind == "literal" => t.push_str(&text),
            _ => merged.push((kind, text)),
        }
    }
    merged
}

impl Interp<'_> {
    /// `Intl.ListFormat.supportedLocalesOf(locales, options)`.
    pub fn lf_supported_locales(&self, locales: &V, options: &V) -> R<V> {
        let requested = self.dtf_requested(locales)?;
        // `CoerceOptionsToObject`: `undefined` is no options, `null` cannot be an object.
        if matches!(options, V::Null) {
            return self.type_error("Intl.ListFormat.supportedLocalesOf called on null or undefined");
        }
        if !options.is_nullish() {
            self.dtf_option(options, "localeMatcher", &["lookup", "best fit"], SERVICE)?;
        }
        let found = requested
            .iter()
            .filter(|r| resolve(&r.tag).is_some())
            .map(|r| V::str(&r.text()))
            .collect();
        Ok(self.array(found))
    }

    /// `new Intl.ListFormat(locales, options)`.
    pub fn construct_list_format(&self, args: &[V]) -> R<V> {
        let a = |i: usize| args.get(i).cloned().unwrap_or(V::Undef);
        let requested = self.dtf_requested(&a(0))?;
        let options = match a(1) {
            V::Undef => {
                let o = O::new(Kind::Plain, None);
                o.0.borrow_mut().set_bare(true);
                V::Obj(o)
            }
            V::Null => return self.type_error("Cannot convert undefined or null to object"),
            other => V::Obj(self.to_object(&other)?),
        };
        self.dtf_option(&options, "localeMatcher", &["lookup", "best fit"], SERVICE)?;
        let locale = requested.iter().find_map(|r| resolve(&r.tag)).unwrap_or("en-US");
        let kind = self.dtf_option(&options, "type", &TYPES, SERVICE)?;
        let style = self.dtf_option(&options, "style", &STYLES, SERVICE)?;
        let t = TYPES.iter().position(|s| Some(*s) == kind.as_deref()).unwrap_or(0);
        let s = STYLES.iter().position(|v| Some(*v) == style.as_deref()).unwrap_or(0);
        Ok(self.intl_object(SERVICE, "Intl.ListFormat.prototype", format!("{locale} {t} {s}")))
    }

    fn lf_of(&self, this: &V, method: &str) -> R<(&'static str, usize, usize)> {
        let state = self.intl_state(this, SERVICE, method)?;
        let p: Vec<&str> = state.state.split(' ').collect();
        let decoded = match (p.first().and_then(|l| engine::resolve(l)), p.get(1), p.get(2)) {
            (Some(l), Some(t), Some(s)) => t
                .parse::<usize>()
                .ok()
                .zip(s.parse::<usize>().ok())
                .map(|(t, s)| (l, t, s)),
            _ => None,
        };
        // The state is only ever written by the constructor; the ranges are checked all the same.
        match decoded {
            Some((l, t, s)) if t < TYPES.len() && s < STYLES.len() => Ok((l, t, s)),
            _ => self.type_error("incompatible receiver"),
        }
    }

    /// `StringListFromIterable`.
    fn lf_items(&self, list: &V) -> R<Vec<Str>> {
        if matches!(list, V::Undef) {
            return Ok(Vec::new());
        }
        let mut out = Vec::new();
        for item in self.iterate(list)? {
            match item {
                V::Str(s) => out.push(s),
                other => {
                    return self.type_error(format!(
                        "Iterable yielded {} which is not a string",
                        self.describe(&other)
                    ))
                }
            }
        }
        Ok(out)
    }

    /// The methods of `Intl.ListFormat` instances.
    pub fn list_format_method(&self, name: &str, this: &V, args: &[V]) -> R<V> {
        let a = |i: usize| args.get(i).cloned().unwrap_or(V::Undef);
        match name {
            "intl.lf.format" => {
                let (l, t, s) = self.lf_of(this, "format")?;
                let items = self.lf_items(&a(0))?;
                let text: String = join(l, t * 3 + s, &items).into_iter().map(|p| p.1).collect();
                self.string_size(text.len())?;
                Ok(V::str(&text))
            }
            "intl.lf.formatToParts" => {
                let (l, t, s) = self.lf_of(this, "formatToParts")?;
                let items = self.lf_items(&a(0))?;
                let parts = join(l, t * 3 + s, &items);
                Ok(self.parts_array(parts.iter().map(|(k, v)| (*k, v.as_str(), None)).collect()))
            }
            "intl.lf.resolvedOptions" => {
                let (l, t, s) = self.lf_of(this, "resolvedOptions")?;
                let o = O::new(Kind::Plain, self.native("Object.prototype").obj().cloned());
                o.set_own("locale", V::str(l));
                o.set_own("type", V::str(TYPES[t]));
                o.set_own("style", V::str(STYLES[s]));
                Ok(V::Obj(o))
            }
            _ => self.unsupported(format!("Intl.ListFormat.prototype.{name}")),
        }
    }
}
