//! `Intl.RelativeTimeFormat`: options read as V8 reads them, and the text ICU 78's RelativeDateTimeFormatter writes,
//! from the names and patterns of `intl_relative_data` and the numbers of `intl_number`.

use super::interp::{Ctl, Interp, R};
use super::intl_number::{self as engine, Display, Format, Grouping, Notation, Num, Operands, RoundingMode};
use super::intl_number::{RoundingType, SignDisplay, Style};
use super::intl_relative_data as data;
use super::value::{Kind, Slot, O, V};
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::OnceLock;

const SERVICE: &str = "Intl.RelativeTimeFormat";
const STYLES: [&str; 3] = ["long", "short", "narrow"];
const UNITS: [&str; 8] = ["year", "quarter", "month", "week", "day", "hour", "minute", "second"];

/// The lines of `intl_relative_data`: tag → entries.
fn records() -> &'static HashMap<&'static str, HashMap<&'static str, &'static str>> {
    static MAP: OnceLock<HashMap<&'static str, HashMap<&'static str, &'static str>>> = OnceLock::new();
    MAP.get_or_init(|| {
        data::LOCALES
            .lines()
            .filter_map(|line| {
                let (tag, rest) = line.split_once('\t')?;
                let entries = rest.split('\u{1}').filter_map(|e| e.split_once('\u{2}')).collect();
                Some((tag, entries))
            })
            .collect()
    })
}

/// The names and patterns of one locale, its parents' filled in.
struct Names {
    entries: HashMap<&'static str, &'static str>,
}

thread_local! {
    static NAMES: RefCell<HashMap<&'static str, Rc<Names>>> = RefCell::new(HashMap::new());
}

fn names(tag: &'static str) -> Rc<Names> {
    if let Some(n) = NAMES.with(|c| c.borrow().get(tag).cloned()) {
        return n;
    }
    let mut entries: HashMap<&'static str, &'static str> = HashMap::new();
    let mut key = Some(tag);
    while let Some(k) = key {
        if let Some(r) = records().get(k) {
            for (e, v) in r {
                entries.entry(e).or_insert(v);
            }
        }
        key = engine::parent_tag(k);
    }
    let n = Rc::new(Names { entries });
    NAMES.with(|c| c.borrow_mut().insert(tag, n.clone()));
    n
}

impl Names {
    /// An entry; `\u{3}` stands for one the locale lacks although its parent has it.
    fn get(&self, key: &str) -> Option<&'static str> {
        self.entries.get(key).copied().filter(|v| *v != "\u{3}")
    }

    /// The name of an offset of -2…2, if the style or a wider one has it.
    fn offset(&self, style: usize, unit: usize, offset: i32) -> Option<&'static str> {
        let kind = b"abcde"[(offset + 2) as usize] as char;
        (0..=style)
            .rev()
            .find_map(|s| self.get(&format!("{s}{unit}{kind}")))
            .filter(|v| *v != "\u{4}")
    }

    /// The future or past pattern of a plural category: the style's own, its `other`, or the wider style's.
    fn pattern(&self, style: usize, unit: usize, future: bool, category: &str) -> Option<&'static str> {
        let dir = if future { 'F' } else { 'P' };
        let letter = |c: &str| match c {
            "zero" => 'z',
            "one" => 'o',
            "two" => 't',
            "few" => 'f',
            "many" => 'm',
            _ => 'x',
        };
        let other = |s: usize| (0..=s).rev().find_map(|w| self.get(&format!("{w}{unit}{dir}x")));
        if category != "other" {
            if let Some(p) = self.get(&format!("{style}{unit}{dir}{}", letter(category))) {
                return Some(p);
            }
        }
        other(style)
    }
}

/// A formatter as it is kept on its object.
struct Resolved {
    locale: &'static str,
    style: usize,
    auto: bool,
    numbering: String,
}

impl Resolved {
    fn encode(&self) -> String {
        format!("{} {} {} {}", self.locale, self.style, self.auto, self.numbering)
    }

    fn decode(text: &str) -> Option<Resolved> {
        let p: Vec<&str> = text.split(' ').collect();
        Some(Resolved {
            locale: engine::resolve(p.first()?)?,
            style: p.get(1)?.parse().ok()?,
            auto: *p.get(2)? == "true",
            numbering: p.get(3)?.to_string(),
        })
    }
}

/// The decimal format ICU's relative time formatter writes its numbers with.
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
        mode: RoundingMode::HalfEven,
        increment: 1,
        strip_if_integer: false,
        grouping: Grouping::Auto,
        notation: Notation::Standard,
        sign: SignDisplay::Auto,
    }
}

impl Interp<'_> {
    /// `Intl.RelativeTimeFormat.supportedLocalesOf(locales, options)`.
    pub fn rtf_supported_locales(&self, locales: &V, options: &V) -> R<V> {
        let requested = self.dtf_requested(locales)?;
        if !options.is_nullish() {
            self.dtf_option(options, "localeMatcher", &["lookup", "best fit"], SERVICE)?;
        }
        let found = requested
            .iter()
            .filter(|r| engine::resolve(&r.tag).is_some())
            .map(|r| V::str(&r.text()))
            .collect();
        Ok(self.array(found))
    }

    /// `new Intl.RelativeTimeFormat(locales, options)`.
    pub fn construct_relative_time_format(&self, args: &[V]) -> R<V> {
        let a = |i: usize| args.get(i).cloned().unwrap_or(V::Undef);
        let requested = self.dtf_requested(&a(0))?;
        let options = match a(1) {
            V::Undef => {
                let o = O::new(Kind::Plain, None);
                o.0.borrow_mut().bare = true;
                V::Obj(o)
            }
            V::Null => return self.type_error("Cannot convert undefined or null to object"),
            other => V::Obj(self.to_object(&other)?),
        };
        self.dtf_option(&options, "localeMatcher", &["lookup", "best fit"], SERVICE)?;
        let numbering_option = self.dtf_option(&options, "numberingSystem", &[], SERVICE)?;
        if let Some(nu) = &numbering_option {
            let ok = nu
                .split('-')
                .all(|p| (3..=8).contains(&p.len()) && p.bytes().all(|b| b.is_ascii_alphanumeric()));
            if !ok {
                return Err(Ctl::Throw(
                    self.error("RangeError", &format!("Invalid numberingSystem : {nu}")),
                ));
            }
        }
        let (locale, keyword) = requested
            .iter()
            .find_map(|r| engine::resolve(&r.tag).map(|l| (l, r.keyword("nu"))))
            .unwrap_or(("en-US", None));
        let numbering = match &numbering_option {
            Some(n) => Some(n.to_string()).filter(|n| engine::is_numbering_system(n)),
            None => keyword.filter(|n| engine::is_numbering_system(n)),
        };
        let default = engine::locale(locale).numbering;
        let numbering = numbering.unwrap_or_else(|| default.to_string());
        // The resolved locale keeps an `nu` keyword when it is what the formatter uses.
        let locale_text = match requested
            .iter()
            .find(|r| engine::resolve(&r.tag).is_some())
            .and_then(|r| r.keyword("nu"))
        {
            Some(k) if k == numbering && numbering_option.as_deref().is_none_or(|o| *o == *k) => {
                format!("{locale}-u-nu-{k}")
            }
            _ => locale.to_string(),
        };
        let style = self.dtf_option(&options, "style", &STYLES, SERVICE)?;
        let numeric = self.dtf_option(&options, "numeric", &["always", "auto"], SERVICE)?;
        let resolved = Resolved {
            locale,
            style: STYLES.iter().position(|s| Some(*s) == style.as_deref()).unwrap_or(0),
            auto: numeric.as_deref() == Some("auto"),
            numbering,
        };
        let proto = self.native("Intl.RelativeTimeFormat.prototype").obj().cloned();
        let o = O::new(Kind::Plain, proto);
        o.set_own("@@rtf", V::str(&resolved.encode()));
        o.set_own("@@rtfLocale", V::str(&locale_text));
        Ok(V::Obj(o))
    }

    fn rtf_of(&self, this: &V, method: &str) -> R<(Resolved, Rc<str>)> {
        let (text, locale) = match this {
            V::Obj(o) => (o.own("@@rtf"), o.own("@@rtfLocale")),
            _ => (None, None),
        };
        let (Some(Slot::Data(V::Str(text))), Some(Slot::Data(V::Str(locale)))) = (text, locale) else {
            return self.type_error(format!(
                "Method Intl.RelativeTimeFormat.prototype.{method} called on incompatible receiver {}",
                self.describe(this)
            ));
        };
        match Resolved::decode(&text) {
            Some(r) => Ok((r, locale)),
            None => self.type_error("incompatible receiver"),
        }
    }

    /// The parts of `format(value, unit)`: type, text and whether the part is the number's.
    fn rtf_parts(
        &self,
        r: &Resolved,
        value: &V,
        unit: &V,
        method: &str,
    ) -> R<(Vec<(&'static str, String)>, &'static str)> {
        let x = self.to_num(value)?;
        let unit_text = self.to_str(unit)?;
        if !x.is_finite() {
            return Err(Ctl::Throw(self.error(
                "RangeError",
                &format!("Value need to be finite number for Intl.RelativeTimeFormat.prototype.{method}()"),
            )));
        }
        let singular = unit_text.strip_suffix('s').unwrap_or(&unit_text);
        let Some(u) = UNITS.iter().position(|n| *n == singular) else {
            return Err(Ctl::Throw(self.error(
                "RangeError",
                &format!("Invalid unit argument for Intl.RelativeTimeFormat.prototype.{method}() '{unit_text}'"),
            )));
        };
        let unit_name = UNITS[u];
        let loc = engine::locale(r.locale);
        if r.numbering != loc.numbering {
            return self.unsupported(format!(
                "Intl.RelativeTimeFormat with the numbering system {}",
                r.numbering
            ));
        }
        let names = names(r.locale);
        if r.auto && x > -2.1 && x < 2.1 {
            // ICU allows 1% either side of -2…2.
            let hundred = x * 100.0;
            let i = if hundred < 0.0 {
                (hundred - 0.5) as i32
            } else {
                (hundred + 0.5) as i32
            };
            if i % 100 == 0 {
                if let Some(name) = names.offset(r.style, u, i / 100) {
                    return Ok((vec![("literal", name.to_string())], unit_name));
                }
            }
        }
        let future = !x.is_sign_negative();
        let number = Num::from_f64(x.abs());
        let format = decimal();
        let (int, frac) = format.digits(&number).unwrap_or_default();
        let category = engine::plural_of(
            r.locale,
            false,
            &Operands {
                int: &int,
                frac: &frac,
                exponent: 0,
            },
        );
        let Some(pattern) = names.pattern(r.style, u, future, category.name()) else {
            return self.unsupported(format!("Intl.RelativeTimeFormat: no pattern for {unit_name}"));
        };
        let formatted = match format.format(&loc, &number) {
            Ok(f) => f,
            Err(what) => return self.unsupported(format!("Intl.RelativeTimeFormat: {what}")),
        };
        let mut parts: Vec<(&'static str, String)> = Vec::new();
        match pattern.split_once("{0}") {
            Some((before, after)) => {
                if !before.is_empty() {
                    parts.push(("literal", before.to_string()));
                }
                parts.extend(formatted.parts.into_iter().map(|p| (p.kind, p.text)));
                if !after.is_empty() {
                    parts.push(("literal", after.to_string()));
                }
            }
            None => parts.push(("literal", pattern.to_string())),
        }
        Ok((parts, unit_name))
    }

    /// The methods of `Intl.RelativeTimeFormat` instances.
    pub fn relative_time_method(&self, name: &str, this: &V, args: &[V]) -> R<V> {
        let a = |i: usize| args.get(i).cloned().unwrap_or(V::Undef);
        match name {
            "intl.rtf.format" => {
                let (r, _) = self.rtf_of(this, "format")?;
                let (parts, _) = self.rtf_parts(&r, &a(0), &a(1), "format")?;
                Ok(V::str(&parts.into_iter().map(|p| p.1).collect::<String>()))
            }
            "intl.rtf.formatToParts" => {
                let (r, _) = self.rtf_of(this, "formatToParts")?;
                let (parts, unit) = self.rtf_parts(&r, &a(0), &a(1), "formatToParts")?;
                let items = parts
                    .into_iter()
                    .map(|(kind, text)| {
                        let o = O::new(Kind::Plain, self.native("Object.prototype").obj().cloned());
                        o.set_own("type", V::str(kind));
                        o.set_own("value", V::str(&text));
                        if kind != "literal" {
                            o.set_own("unit", V::str(unit));
                        }
                        V::Obj(o)
                    })
                    .collect();
                Ok(self.array(items))
            }
            "intl.rtf.resolvedOptions" => {
                let (r, locale) = self.rtf_of(this, "resolvedOptions")?;
                let o = O::new(Kind::Plain, self.native("Object.prototype").obj().cloned());
                o.set_own("locale", V::Str(locale));
                o.set_own("style", V::str(STYLES[r.style]));
                o.set_own("numeric", V::str(if r.auto { "auto" } else { "always" }));
                o.set_own("numberingSystem", V::str(&r.numbering));
                Ok(V::Obj(o))
            }
            _ => self.unsupported(format!("Intl.RelativeTimeFormat.prototype.{name}")),
        }
    }
}
