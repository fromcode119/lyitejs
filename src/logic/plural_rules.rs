//! `Intl.PluralRules`: options read as V8 reads them, the number rounded as its ICU number formatter rounds it, and
//! the category chosen by ICU 78's cardinal or ordinal rules (`intl_number`, `intl_plural_data`).

use super::interp::{Ctl, Interp, R};
use super::intl_number::{
    self as engine, Display, Format, Grouping, Notation, Num, Operands, Plural, RoundingMode, RoundingType,
    SignDisplay, Style,
};
use super::value::{Kind, O, V};

const SERVICE: &str = "Intl.PluralRules";

/// A plural rules object as it is kept: the resolved locale, cardinal or ordinal, and the digit options.
struct Resolved {
    locale: &'static str,
    ordinal: bool,
    format: Format,
}

impl Resolved {
    fn encode(&self) -> String {
        let f = &self.format;
        format!(
            "{} {} {} {} {} {} {} {:?} {} {} {}",
            self.locale,
            self.ordinal,
            f.min_int,
            f.min_frac,
            f.max_frac,
            f.min_sig,
            f.max_sig,
            f.rounding,
            f.mode.name(),
            f.increment,
            f.strip_if_integer
        )
    }

    fn decode(text: &str) -> Option<Resolved> {
        let p: Vec<&str> = text.split(' ').collect();
        let n = |i: usize| p.get(i).and_then(|v| v.parse::<usize>().ok());
        let (min_int, min_frac, max_frac, min_sig, max_sig) = (n(2)?, n(3)?, n(4)?, n(5)?, n(6)?);
        Some(Resolved {
            // `en-US`, the default when nothing requested is available, is kept as it is.
            locale: match *p.first()? {
                "en-US" => "en-US",
                tag => engine::plural_locale(tag)?,
            },
            ordinal: *p.get(1)? == "true",
            format: digits_format(
                min_int,
                min_frac,
                max_frac,
                min_sig,
                max_sig,
                match *p.get(7)? {
                    "Significant" => RoundingType::Significant,
                    "MorePrecision" => RoundingType::MorePrecision,
                    "LessPrecision" => RoundingType::LessPrecision,
                    _ => RoundingType::Fraction,
                },
                RoundingMode::named(p.get(8)?)?,
                p.get(9)?.parse().ok()?,
                *p.get(10)? == "true",
            ),
        })
        .filter(|r| super::number_format::digits_in_range(&r.format))
    }
}

#[allow(clippy::too_many_arguments)]
fn digits_format(
    min_int: usize,
    min_frac: usize,
    max_frac: usize,
    min_sig: usize,
    max_sig: usize,
    rounding: RoundingType,
    mode: RoundingMode,
    increment: u32,
    strip_if_integer: bool,
) -> Format {
    Format {
        style: Style::Decimal,
        currency: None,
        display: Display::Symbol,
        accounting: false,
        min_int,
        min_frac,
        max_frac,
        min_sig,
        max_sig,
        rounding,
        mode,
        increment,
        strip_if_integer,
        grouping: Grouping::Off,
        notation: Notation::Standard,
        sign: SignDisplay::Auto,
        unit: None,
        unit_width: super::intl_unit::Width::Short,
    }
}

impl Interp<'_> {
    /// `Intl.PluralRules.supportedLocalesOf(locales, options)`.
    pub fn pr_supported_locales(&self, locales: &V, options: &V) -> R<V> {
        let requested = self.dtf_requested(locales)?;
        // `CoerceOptionsToObject`: `undefined` is no options, `null` cannot be an object.
        if matches!(options, V::Null) {
            return self.type_error("Intl.PluralRules.supportedLocalesOf called on null or undefined");
        }
        if !options.is_nullish() {
            self.dtf_option(options, "localeMatcher", &["lookup", "best fit"], SERVICE)?;
        }
        let found = requested
            .iter()
            .filter(|r| engine::plural_locale(&r.tag).is_some())
            .map(|r| V::str(&r.text()))
            .collect();
        Ok(self.array(found))
    }

    /// `new Intl.PluralRules(locales, options)`.
    pub fn construct_plural_rules(&self, args: &[V]) -> R<V> {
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
        let ordinal = self
            .dtf_option(&options, "type", &["cardinal", "ordinal"], SERVICE)?
            .as_deref()
            == Some("ordinal");
        let locale = requested
            .iter()
            .find_map(|r| engine::plural_locale(&r.tag))
            .unwrap_or("en-US");
        let d = self.digit_options(&options, 0, 3, false, SERVICE)?;
        let resolved = Resolved {
            locale,
            ordinal,
            format: digits_format(
                d.min_int,
                d.min_frac,
                d.max_frac,
                d.min_sig,
                d.max_sig,
                d.rounding,
                d.mode,
                d.increment,
                d.strip_if_integer,
            ),
        };
        Ok(self.intl_object(SERVICE, "Intl.PluralRules.prototype", resolved.encode()))
    }

    fn pr_of(&self, this: &V, method: &str) -> R<Resolved> {
        let state = self.intl_state(this, SERVICE, method)?;
        match Resolved::decode(&state.state) {
            Some(r) => Ok(r),
            None => self.type_error("incompatible receiver"),
        }
    }

    /// The category of a number: rounded as the formatter rounds it, then chosen by the rules.
    fn pr_category(&self, r: &Resolved, x: f64) -> Plural {
        match r.format.digits(&Num::from_f64(x)) {
            Some((int, frac)) => engine::plural_of(
                r.locale,
                r.ordinal,
                &Operands {
                    int: &int,
                    frac: &frac,
                    exponent: 0,
                },
            ),
            None => Plural::Other,
        }
    }

    /// The methods of `Intl.PluralRules` instances.
    pub fn plural_rules_method(&self, name: &str, this: &V, args: &[V]) -> R<V> {
        let a = |i: usize| args.get(i).cloned().unwrap_or(V::Undef);
        match name {
            "intl.pr.select" => {
                let r = self.pr_of(this, "select")?;
                let x = self.to_num(&a(0))?;
                Ok(V::str(self.pr_category(&r, x).name()))
            }
            "intl.pr.selectRange" => {
                let r = self.pr_of(this, "selectRange")?;
                let (start, end) = (a(0), a(1));
                if matches!(start, V::Undef) {
                    return self.type_error("Invalid startRange : undefined");
                }
                if matches!(end, V::Undef) {
                    return self.type_error("Invalid endRange : undefined");
                }
                let x = self.to_num(&start)?;
                let y = self.to_num(&end)?;
                if x.is_nan() {
                    return Err(Ctl::Throw(self.error("RangeError", "Invalid startRange : NaN")));
                }
                if y.is_nan() {
                    return Err(Ctl::Throw(self.error("RangeError", "Invalid endRange : NaN")));
                }
                let p = engine::plural_range(r.locale, self.pr_category(&r, x), self.pr_category(&r, y));
                Ok(V::str(p.name()))
            }
            "intl.pr.resolvedOptions" => {
                let r = self.pr_of(this, "resolvedOptions")?;
                let f = &r.format;
                let o = O::new(Kind::Plain, self.native("Object.prototype").obj().cloned());
                let num = |n: usize| V::Num(n as f64);
                o.set_own("locale", V::str(r.locale));
                o.set_own("type", V::str(if r.ordinal { "ordinal" } else { "cardinal" }));
                o.set_own("minimumIntegerDigits", num(f.min_int));
                // V8 reads these back from the formatter's skeleton: significant digits when it has them.
                if f.rounding == RoundingType::Fraction {
                    o.set_own("minimumFractionDigits", num(f.min_frac));
                    o.set_own("maximumFractionDigits", num(f.max_frac));
                } else {
                    o.set_own("minimumSignificantDigits", num(f.min_sig));
                    o.set_own("maximumSignificantDigits", num(f.max_sig));
                }
                let categories = engine::plural_categories(r.locale, r.ordinal)
                    .into_iter()
                    .map(V::str)
                    .collect();
                o.set_own("pluralCategories", self.array(categories));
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
                Ok(V::Obj(o))
            }
            _ => self.unsupported(format!("Intl.PluralRules.prototype.{name}")),
        }
    }
}
