//! `Intl.NumberFormat` and `Number.prototype.toLocaleString`: options read and checked as ECMA-402 and V8 read them,
//! numbers and ranges written by `intl_number`, in the locale's numbering system or the one asked for.

use super::interp::{Ctl, Interp, R};
use super::intl_number::{
    self as engine, Display, Format, Grouping, Notation, Num, RoundingMode, RoundingType, SignDisplay, Style,
};
use super::intl_unit::Width;
use super::value::{Kind, O, V};
use crate::logic::jstr::Str;

/// A formatter as it is kept on its object: the resolved locale and every resolved option.
struct Resolved {
    locale: &'static str,
    /// The numbering system the numbers are written with, and whether the locale names it (`ar-u-nu-arab`).
    numbering: &'static str,
    shown: bool,
    format: Format,
}

impl Resolved {
    fn encode(&self) -> String {
        let f = &self.format;
        format!(
            "{} {:?} {} {:?} {} {} {} {} {} {} {:?} {} {:?} {:?} {:?} {} {} {} {:?} {} {}",
            self.locale,
            f.style,
            f.currency.as_deref().unwrap_or("-"),
            f.display,
            f.accounting,
            f.min_int,
            f.min_frac,
            f.max_frac,
            f.min_sig,
            f.max_sig,
            f.rounding,
            f.strip_if_integer,
            f.grouping,
            f.notation,
            f.sign,
            f.mode.name(),
            f.increment,
            f.unit.as_deref().unwrap_or("-"),
            f.unit_width,
            self.numbering,
            self.shown
        )
    }

    fn decode(text: &str) -> Option<Resolved> {
        let p: Vec<&str> = text.split(' ').collect();
        let locale = engine::resolve(p.first()?)?;
        let n = |i: usize| p.get(i).and_then(|v| v.parse::<usize>().ok());
        Some(Resolved {
            locale,
            numbering: engine::locale_in(locale, p.get(19)?).numbering,
            shown: *p.get(20)? == "true",
            format: Format {
                style: match *p.get(1)? {
                    "Percent" => Style::Percent,
                    "Currency" => Style::Currency,
                    "Unit" => Style::Unit,
                    _ => Style::Decimal,
                },
                currency: p.get(2).filter(|c| **c != "-").map(|c| c.to_string()),
                display: match *p.get(3)? {
                    "Narrow" => Display::Narrow,
                    "Code" => Display::Code,
                    "Name" => Display::Name,
                    _ => Display::Symbol,
                },
                accounting: *p.get(4)? == "true",
                min_int: n(5)?,
                min_frac: n(6)?,
                max_frac: n(7)?,
                min_sig: n(8)?,
                max_sig: n(9)?,
                rounding: match *p.get(10)? {
                    "Significant" => RoundingType::Significant,
                    "MorePrecision" => RoundingType::MorePrecision,
                    "LessPrecision" => RoundingType::LessPrecision,
                    _ => RoundingType::Fraction,
                },
                strip_if_integer: *p.get(11)? == "true",
                grouping: match *p.get(12)? {
                    "Off" => Grouping::Off,
                    "Always" => Grouping::Always,
                    "Min2" => Grouping::Min2,
                    _ => Grouping::Auto,
                },
                notation: match *p.get(13)? {
                    "Short" => Notation::Short,
                    "Long" => Notation::Long,
                    "Scientific" => Notation::Scientific,
                    "Engineering" => Notation::Engineering,
                    _ => Notation::Standard,
                },
                sign: match *p.get(14)? {
                    "Never" => SignDisplay::Never,
                    "Always" => SignDisplay::Always,
                    "ExceptZero" => SignDisplay::ExceptZero,
                    "Negative" => SignDisplay::Negative,
                    _ => SignDisplay::Auto,
                },
                mode: RoundingMode::named(p.get(15)?)?,
                increment: p.get(16)?.parse().ok()?,
                unit: match *p.get(17)? {
                    "-" => None,
                    u if super::intl_unit::is_well_formed(u) => Some(u.to_string()),
                    _ => return None,
                },
                unit_width: match *p.get(18)? {
                    "Short" => Width::Short,
                    "Narrow" => Width::Narrow,
                    "Long" => Width::Long,
                    _ => return None,
                },
            },
        })
        .filter(|r| (r.format.style == Style::Unit) == r.format.unit.is_some())
        .filter(|r| digits_in_range(&r.format))
    }
}

/// Whether digit options are ones the constructor can resolve to: integers 1 to 21, fractions up to 100,
/// significant digits up to 21 and an increment of at most 5000.
pub(super) fn digits_in_range(f: &Format) -> bool {
    (1..=21).contains(&f.min_int)
        && f.min_frac <= f.max_frac
        && f.max_frac <= 100
        && f.min_sig <= f.max_sig
        && f.max_sig <= 21
        && (1..=5000).contains(&f.increment)
}

/// The digit options of `SetNumberFormatDigitOptions`, resolved.
pub(super) struct Digits {
    pub min_int: usize,
    pub min_frac: usize,
    pub max_frac: usize,
    pub min_sig: usize,
    pub max_sig: usize,
    pub rounding: RoundingType,
    pub mode: RoundingMode,
    pub increment: u32,
    pub strip_if_integer: bool,
}

const ROUNDING_INCREMENTS: [f64; 15] = [
    1.0, 2.0, 5.0, 10.0, 20.0, 25.0, 50.0, 100.0, 200.0, 250.0, 500.0, 1000.0, 2000.0, 2500.0, 5000.0,
];

impl Interp<'_> {
    fn nf_range_error<T>(&self, message: &str) -> R<T> {
        Err(Ctl::Throw(self.error("RangeError", message)))
    }

    /// `GetOption` for a string option: absent is `None`, a value outside `allowed` a RangeError.
    fn nf_option(&self, options: &V, key: &str, allowed: &[&str]) -> R<Option<Str>> {
        let value = self.get_str(options, key)?;
        if matches!(value, V::Undef) {
            return Ok(None);
        }
        let text = self.to_str(&value)?;
        if !allowed.is_empty() && !allowed.contains(&&*text) {
            return self.nf_range_error(&format!(
                "Value {text} out of range for Intl.NumberFormat options property {key}"
            ));
        }
        Ok(Some(text))
    }

    /// `DefaultNumberOption`: absent is `fallback`, anything outside `min..=max` a RangeError.
    fn nf_number(&self, value: &V, key: &str, min: f64, max: f64, fallback: Option<usize>) -> R<Option<usize>> {
        if matches!(value, V::Undef) {
            return Ok(fallback);
        }
        let n = self.to_num(value)?;
        if n.is_nan() || n < min || n > max {
            return self.nf_range_error(&format!("{key} value is out of range."));
        }
        Ok(Some(n.floor() as usize))
    }

    /// `Intl.NumberFormat.supportedLocalesOf(locales, options)`.
    pub fn nf_supported_locales(&self, locales: &V, options: &V) -> R<V> {
        let requested = self.dtf_requested(locales)?;
        // `CoerceOptionsToObject`: `undefined` is no options, `null` cannot be an object.
        if matches!(options, V::Null) {
            return self.type_error("Intl.NumberFormat.supportedLocalesOf called on null or undefined");
        }
        if !options.is_nullish() {
            self.nf_option(options, "localeMatcher", &["lookup", "best fit"])?;
        }
        let found = requested
            .iter()
            .filter(|r| engine::resolve(&r.tag).is_some())
            .map(|r| V::str(&r.text()))
            .collect();
        Ok(self.array(found))
    }

    fn nf_resolve(&self, locales: &V, options: &V) -> R<Resolved> {
        let requested = self.dtf_requested(locales)?;
        let options = match options {
            // No options: an object with no prototype, so nothing set on `Object.prototype` is read as one.
            V::Undef => {
                let o = O::new(Kind::Plain, None);
                o.0.borrow_mut().set_bare(true);
                V::Obj(o)
            }
            V::Null => return self.type_error("Cannot convert undefined or null to object"),
            other => other.clone(),
        };
        let none: &[&str] = &[];
        self.nf_option(&options, "localeMatcher", &["lookup", "best fit"])?;
        let numbering = self.nf_option(&options, "numberingSystem", none)?;
        if let Some(nu) = &numbering {
            let ok = nu
                .split('-')
                .all(|p| (3..=8).contains(&p.len()) && p.bytes().all(|b| b.is_ascii_alphanumeric()));
            if !ok {
                return self.nf_range_error(&format!("Invalid numberingSystem : {nu}"));
            }
        }
        // ResolveLocale: the first requested locale with data, and its `nu` keyword. An option replaces the keyword,
        // and a name that is not a numbering system Node writes with leaves the locale's own.
        let (locale, keyword) = requested
            .iter()
            .find_map(|r| engine::resolve(&r.tag).map(|l| (l, r.keyword("nu"))))
            .unwrap_or(("en-US", None));
        let wanted = match &numbering {
            Some(n) => Some(n.to_string()),
            None => keyword.clone(),
        };
        let data = engine::locale_in(locale, wanted.as_deref().unwrap_or(""));
        // The locale names the keyword when the formatter writes with it.
        let shown = keyword.is_some_and(|k| k == data.numbering && numbering.as_deref().is_none_or(|o| *o == *k));
        let style = self.nf_option(&options, "style", &["decimal", "percent", "currency", "unit"])?;
        let currency = self.nf_option(&options, "currency", none)?;
        let style = match style.as_deref() {
            None | Some("decimal") => Style::Decimal,
            Some("percent") => Style::Percent,
            Some("currency") => Style::Currency,
            _ => Style::Unit,
        };
        let currency = match currency {
            None if style == Style::Currency => {
                return self.type_error("Currency code is required with currency style.")
            }
            None => None,
            Some(c) if c.len() == 3 && c.bytes().all(|b| b.is_ascii_alphabetic()) => Some(c.to_ascii_uppercase()),
            Some(c) => return self.nf_range_error(&format!("Invalid currency code : {c}")),
        };
        let display = self.nf_option(&options, "currencyDisplay", &["code", "symbol", "narrowSymbol", "name"])?;
        let sign_kind = self.nf_option(&options, "currencySign", &["standard", "accounting"])?;
        let unit = self.nf_option(&options, "unit", none)?;
        match &unit {
            None if style == Style::Unit => return self.type_error("Invalid unit argument for Intl.NumberFormat() ''"),
            Some(u) if !super::intl_unit::is_well_formed(u) => {
                return self.nf_range_error(&format!("Invalid unit argument for Intl.NumberFormat() '{u}'"))
            }
            _ => {}
        }
        let unit_width = match self
            .nf_option(&options, "unitDisplay", &["short", "narrow", "long"])?
            .as_deref()
        {
            Some("narrow") => Width::Narrow,
            Some("long") => Width::Long,
            _ => Width::Short,
        };
        let (default_min_frac, default_max_frac) = match (style, &currency) {
            (Style::Currency, Some(c)) => {
                let d = engine::currency_digits(c);
                (d, d)
            }
            (Style::Percent, _) => (0, 0),
            _ => (0, 3),
        };
        let notation = self.nf_option(
            &options,
            "notation",
            &["standard", "scientific", "engineering", "compact"],
        )?;
        let compact = notation.as_deref() == Some("compact");
        let digits = self.digit_options(
            &options,
            default_min_frac,
            default_max_frac,
            compact,
            "Intl.NumberFormat",
        )?;
        let compact_display = self.nf_option(&options, "compactDisplay", &["short", "long"])?;
        let grouping_value = self.get_str(&options, "useGrouping")?;
        let default_grouping = if compact { Grouping::Min2 } else { Grouping::Auto };
        let grouping = match &grouping_value {
            V::Undef => default_grouping,
            V::Bool(true) => Grouping::Always,
            v if !v.truthy() => Grouping::Off,
            v => match &*self.to_str(v)? {
                "min2" => Grouping::Min2,
                "auto" => Grouping::Auto,
                "always" => Grouping::Always,
                "true" | "false" => default_grouping,
                other => {
                    return self.nf_range_error(&format!(
                        "Value {other} out of range for Intl.NumberFormat options property useGrouping"
                    ))
                }
            },
        };
        let sign = match self
            .nf_option(
                &options,
                "signDisplay",
                &["auto", "never", "always", "exceptZero", "negative"],
            )?
            .as_deref()
        {
            Some("never") => SignDisplay::Never,
            Some("always") => SignDisplay::Always,
            Some("exceptZero") => SignDisplay::ExceptZero,
            Some("negative") => SignDisplay::Negative,
            _ => SignDisplay::Auto,
        };
        let notation = match (notation.as_deref(), compact_display.as_deref()) {
            (Some("scientific"), _) => Notation::Scientific,
            (Some("engineering"), _) => Notation::Engineering,
            (Some("compact"), Some("long")) => Notation::Long,
            (Some("compact"), _) => Notation::Short,
            _ => Notation::Standard,
        };
        Ok(Resolved {
            locale,
            numbering: data.numbering,
            shown,
            format: Format {
                style,
                currency,
                display: match display.as_deref() {
                    Some("code") => Display::Code,
                    Some("narrowSymbol") => Display::Narrow,
                    Some("name") => Display::Name,
                    _ => Display::Symbol,
                },
                accounting: sign_kind.as_deref() == Some("accounting"),
                min_int: digits.min_int,
                min_frac: digits.min_frac,
                max_frac: digits.max_frac,
                min_sig: digits.min_sig,
                max_sig: digits.max_sig,
                rounding: digits.rounding,
                mode: digits.mode,
                increment: digits.increment,
                strip_if_integer: digits.strip_if_integer,
                grouping,
                notation,
                sign,
                unit: unit.filter(|_| style == Style::Unit).map(|u| u.to_string()),
                unit_width,
            },
        })
    }

    /// `SetNumberFormatDigitOptions` as V8 reads it, for `Intl.NumberFormat` and `Intl.PluralRules`.
    pub(super) fn digit_options(
        &self,
        options: &V,
        default_min_frac: usize,
        default_max_frac: usize,
        compact: bool,
        service: &str,
    ) -> R<Digits> {
        let min_int = self
            .nf_number(
                &self.get_str(options, "minimumIntegerDigits")?,
                "minimumIntegerDigits",
                1.0,
                21.0,
                Some(1),
            )?
            .unwrap_or(1);
        let mnfd = self.get_str(options, "minimumFractionDigits")?;
        let mxfd = self.get_str(options, "maximumFractionDigits")?;
        let mnsd = self.get_str(options, "minimumSignificantDigits")?;
        let mxsd = self.get_str(options, "maximumSignificantDigits")?;
        let increment_value = self.get_str(options, "roundingIncrement")?;
        let mut increment = 1;
        if !matches!(increment_value, V::Undef) {
            let n = self.to_num(&increment_value)?;
            if n.is_nan() || !(1.0..=5000.0).contains(&n) || !ROUNDING_INCREMENTS.contains(&n.floor()) {
                return self.nf_range_error("roundingIncrement value is out of range.");
            }
            increment = n.floor() as u32;
        }
        let mode = self.dtf_option(options, "roundingMode", &RoundingMode::NAMES, service)?;
        let mode = mode
            .as_deref()
            .and_then(RoundingMode::named)
            .unwrap_or(RoundingMode::HalfExpand);
        let priority = self.dtf_option(
            options,
            "roundingPriority",
            &["auto", "morePrecision", "lessPrecision"],
            service,
        )?;
        let trailing = self.dtf_option(options, "trailingZeroDisplay", &["auto", "stripIfInteger"], service)?;
        let has_sd = !matches!(mnsd, V::Undef) || !matches!(mxsd, V::Undef);
        let has_fd = !matches!(mnfd, V::Undef) || !matches!(mxfd, V::Undef);
        let auto = matches!(priority.as_deref(), None | Some("auto"));
        let (mut need_sd, mut need_fd) = (true, true);
        if auto {
            need_sd = has_sd;
            if need_sd || (!has_fd && compact) {
                need_fd = false;
            }
        }
        let (mut min_sig, mut max_sig) = (1, 21);
        if need_sd && has_sd {
            min_sig = self
                .nf_number(&mnsd, "minimumSignificantDigits", 1.0, 21.0, Some(1))?
                .unwrap_or(1);
            max_sig = self
                .nf_number(&mxsd, "maximumSignificantDigits", min_sig as f64, 21.0, Some(21))?
                .unwrap_or(21);
        }
        let (mut min_frac, mut max_frac) = (default_min_frac, default_max_frac);
        if need_fd && has_fd {
            let lo = self.nf_number(&mnfd, "minimumFractionDigits", 0.0, 100.0, None)?;
            let hi = self.nf_number(&mxfd, "maximumFractionDigits", 0.0, 100.0, None)?;
            match (lo, hi) {
                (None, Some(h)) => (min_frac, max_frac) = (default_min_frac.min(h), h),
                (Some(l), None) => (min_frac, max_frac) = (l, default_max_frac.max(l)),
                (Some(l), Some(h)) if l > h => {
                    return self.nf_range_error("maximumFractionDigits value is out of range.")
                }
                (Some(l), Some(h)) => (min_frac, max_frac) = (l, h),
                (None, None) => {}
            }
        }
        let rounding = if !need_sd && !need_fd {
            (min_frac, max_frac, min_sig, max_sig) = (0, 0, 1, 2);
            RoundingType::MorePrecision
        } else {
            match priority.as_deref() {
                Some("morePrecision") => RoundingType::MorePrecision,
                Some("lessPrecision") => RoundingType::LessPrecision,
                _ if has_sd => RoundingType::Significant,
                _ => RoundingType::Fraction,
            }
        };
        if increment != 1 {
            if rounding != RoundingType::Fraction {
                return self.type_error("RoundingType is not fractionDigits");
            }
            if max_frac != min_frac {
                return self.nf_range_error("maximumFractionDigits value is out of range.");
            }
        }
        Ok(Digits {
            min_int,
            min_frac,
            max_frac,
            min_sig,
            max_sig,
            rounding,
            mode,
            increment,
            strip_if_integer: trailing.as_deref() == Some("stripIfInteger"),
        })
    }

    /// `new Intl.NumberFormat(locales, options)`, and the same called without `new`.
    pub fn construct_number_format(&self, args: &[V]) -> R<V> {
        let a = |i: usize| args.get(i).cloned().unwrap_or(V::Undef);
        let resolved = self.nf_resolve(&a(0), &a(1))?;
        Ok(self.intl_object("Intl.NumberFormat", "Intl.NumberFormat.prototype", resolved.encode()))
    }

    /// The mathematical value `format` takes: numbers as they are, strings read exactly as decimals.
    fn nf_value(&self, v: &V) -> R<Num> {
        // A BigInt is written exactly, digit for digit.
        if let Some(b) = super::bigint::of(v) {
            return Ok(Num::from_decimal_text(&b.to_string_radix(10)).unwrap_or(Num::NaN));
        }
        Ok(match v {
            V::Num(n) => Num::from_f64(*n),
            V::Str(s) => match Num::from_decimal_text(s) {
                // V8 reads a decimal string exactly, except one too large for a double, which is infinite.
                Some(Num::Finite(d)) if self.to_num(v)?.is_infinite() => Num::Infinite(d.negative),
                Some(n) => n,
                None => {
                    let n = self.to_num(v)?;
                    if n.abs() > 9_007_199_254_740_992.0 {
                        return self.unsupported("formatting a non-decimal numeric string above 2^53");
                    }
                    Num::from_f64(n)
                }
            },
            V::Obj(_) => {
                let p = self.to_primitive(v)?;
                if matches!(p, V::Obj(_)) {
                    Num::NaN
                } else {
                    return self.nf_value(&p);
                }
            }
            other => Num::from_f64(self.to_num(other)?),
        })
    }

    fn nf_format(&self, resolved: &Resolved, value: &V) -> R<engine::Formatted> {
        let x = self.nf_value(value)?;
        let locale = engine::locale_in(resolved.locale, resolved.numbering);
        match resolved.format.format(&locale, &x) {
            Ok(formatted) => {
                self.string_size(formatted.parts.iter().map(|p| p.text.len()).sum())?;
                Ok(formatted)
            }
            Err(what) => self.unsupported(format!("Intl.NumberFormat: {what}")),
        }
    }

    fn nf_text(&self, resolved: &Resolved, value: &V) -> R<V> {
        Ok(V::Str(Str::from(self.nf_format(resolved, value)?.text())))
    }

    /// `Number.prototype.toLocaleString(locales, options)`: a number format made for the call.
    pub fn locale_number(&self, x: f64, locales: &V, options: &V) -> R<V> {
        let resolved = self.nf_resolve(locales, options)?;
        self.nf_text(&resolved, &V::Num(x))
    }

    fn nf_of(&self, this: &V, method: &str) -> R<Resolved> {
        let state = self.intl_state(this, "Intl.NumberFormat", method)?;
        match Resolved::decode(&state.state) {
            Some(r) => Ok(r),
            None => self.type_error("incompatible receiver"),
        }
    }

    /// The methods and getters of `Intl.NumberFormat` instances.
    pub fn number_format_method(&self, name: &str, this: &V, args: &[V]) -> R<V> {
        let a = |i: usize| args.get(i).cloned().unwrap_or(V::Undef);
        match name {
            "intl.nf.format.get" => {
                let state = self.intl_state(this, "Intl.NumberFormat", "format")?;
                Ok(self.intl_bound_format(this, &state, "intl.nf.format"))
            }
            "intl.nf.format" => {
                let r = self.nf_of(this, "format")?;
                self.nf_text(&r, &a(0))
            }
            "intl.nf.formatToParts" => {
                let r = self.nf_of(this, "formatToParts")?;
                let formatted = self.nf_format(&r, &a(0))?;
                if formatted.misplaced.is_some() {
                    return self.unsupported("formatToParts of a currency name ICU writes with a misplaced digit");
                }
                let items = formatted
                    .parts
                    .into_iter()
                    .map(|p| {
                        let o = O::new(Kind::Plain, None);
                        o.set_own("type", V::str(p.kind));
                        o.set_own("value", V::Str(Str::from(p.text)));
                        V::Obj(o)
                    })
                    .collect();
                Ok(self.array(items))
            }
            "intl.nf.resolvedOptions" => {
                let r = self.nf_of(this, "resolvedOptions")?;
                Ok(V::Obj(self.nf_resolved_options(&r)))
            }
            "intl.nf.formatRange" | "intl.nf.formatRangeToParts" => {
                let r = self.nf_of(this, &name[8..])?;
                for (v, end) in [(a(0), "start"), (a(1), "end")] {
                    if matches!(v, V::Undef) {
                        return self.type_error(format!("Invalid {end} : undefined"));
                    }
                }
                let x = self.nf_value(&a(0))?;
                let y = self.nf_value(&a(1))?;
                for (n, v, end) in [(&x, a(0), "start"), (&y, a(1), "end")] {
                    if matches!(n, Num::NaN) {
                        let text = self.to_str(&v)?;
                        return self.nf_range_error(&format!("Invalid {end} : {text}"));
                    }
                }
                let locale = engine::locale_in(r.locale, r.numbering);
                let parts = match r.format.format_range(&locale, &x, &y) {
                    Ok(parts) => parts,
                    Err(what) => return self.unsupported(format!("Intl.NumberFormat: {what}")),
                };
                self.string_size(parts.iter().map(|p| p.0.text.len()).sum())?;
                if name == "intl.nf.formatRange" {
                    return Ok(V::Str(Str::from(
                        parts.iter().map(|p| p.0.text.as_str()).collect::<String>(),
                    )));
                }
                Ok(self.parts_array(parts.iter().map(|p| (p.0.kind, p.0.text.as_str(), Some(p.1))).collect()))
            }
            _ => self.unsupported(format!("Intl.NumberFormat.prototype.{name}")),
        }
    }

    fn nf_resolved_options(&self, r: &Resolved) -> O {
        let f = &r.format;
        let o = O::new(Kind::Plain, None);
        let num = |n: usize| V::Num(n as f64);
        if r.shown {
            o.set_own("locale", V::str(&format!("{}-u-nu-{}", r.locale, r.numbering)));
        } else {
            o.set_own("locale", V::str(r.locale));
        }
        o.set_own("numberingSystem", V::str(r.numbering));
        o.set_own(
            "style",
            V::str(match f.style {
                Style::Decimal => "decimal",
                Style::Percent => "percent",
                Style::Currency => "currency",
                Style::Unit => "unit",
            }),
        );
        if let (Style::Unit, Some(u)) = (f.style, &f.unit) {
            o.set_own("unit", V::str(u));
            o.set_own(
                "unitDisplay",
                V::str(match f.unit_width {
                    Width::Short => "short",
                    Width::Narrow => "narrow",
                    Width::Long => "long",
                }),
            );
        }
        if let Some(c) = &f.currency {
            if f.style == Style::Currency {
                o.set_own("currency", V::str(c));
                o.set_own(
                    "currencyDisplay",
                    V::str(match f.display {
                        Display::Symbol => "symbol",
                        Display::Narrow => "narrowSymbol",
                        Display::Code => "code",
                        Display::Name => "name",
                    }),
                );
                o.set_own(
                    "currencySign",
                    V::str(if f.accounting { "accounting" } else { "standard" }),
                );
            }
        }
        o.set_own("minimumIntegerDigits", num(f.min_int));
        if f.rounding != RoundingType::Significant {
            o.set_own("minimumFractionDigits", num(f.min_frac));
            o.set_own("maximumFractionDigits", num(f.max_frac));
        }
        if f.rounding != RoundingType::Fraction {
            o.set_own("minimumSignificantDigits", num(f.min_sig));
            o.set_own("maximumSignificantDigits", num(f.max_sig));
        }
        o.set_own(
            "useGrouping",
            match f.grouping {
                Grouping::Off => V::Bool(false),
                Grouping::Auto => V::str("auto"),
                Grouping::Always => V::str("always"),
                Grouping::Min2 => V::str("min2"),
            },
        );
        o.set_own(
            "notation",
            V::str(match f.notation {
                Notation::Standard => "standard",
                Notation::Scientific => "scientific",
                Notation::Engineering => "engineering",
                Notation::Short | Notation::Long => "compact",
            }),
        );
        if f.notation.compact() {
            o.set_own(
                "compactDisplay",
                V::str(if f.notation == Notation::Long { "long" } else { "short" }),
            );
        }
        o.set_own(
            "signDisplay",
            V::str(match f.sign {
                SignDisplay::Auto => "auto",
                SignDisplay::Never => "never",
                SignDisplay::Always => "always",
                SignDisplay::ExceptZero => "exceptZero",
                SignDisplay::Negative => "negative",
            }),
        );
        o.set_own("roundingIncrement", num(f.increment as usize));
        o.set_own("roundingMode", V::str(f.mode.name()));
        o.set_own(
            "roundingPriority",
            V::str(match f.rounding {
                RoundingType::MorePrecision => "morePrecision",
                RoundingType::LessPrecision => "lessPrecision",
                _ => "auto",
            }),
        );
        o.set_own(
            "trailingZeroDisplay",
            V::str(if f.strip_if_integer { "stripIfInteger" } else { "auto" }),
        );
        o
    }
}
