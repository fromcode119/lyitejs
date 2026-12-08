//! The units of `Intl.NumberFormat` (`style: "unit"`): the units ECMA-402 sanctions, alone or as `X-per-Y`, named
//! as ICU 78.3's `LongNameHandler` names them, from ICU's own unit data (`unit/*.res`, read through `icu_data`).

use super::icu_data;
use super::intl_number::Plural;
use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};

/// The sanctioned simple units and the category ICU keeps each under.
const UNITS: [(&str, &str); 45] = [
    ("acre", "area"),
    ("bit", "digital"),
    ("byte", "digital"),
    ("celsius", "temperature"),
    ("centimeter", "length"),
    ("day", "duration"),
    ("degree", "angle"),
    ("fahrenheit", "temperature"),
    ("fluid-ounce", "volume"),
    ("foot", "length"),
    ("gallon", "volume"),
    ("gigabit", "digital"),
    ("gigabyte", "digital"),
    ("gram", "mass"),
    ("hectare", "area"),
    ("hour", "duration"),
    ("inch", "length"),
    ("kilobit", "digital"),
    ("kilobyte", "digital"),
    ("kilogram", "mass"),
    ("kilometer", "length"),
    ("liter", "volume"),
    ("megabit", "digital"),
    ("megabyte", "digital"),
    ("meter", "length"),
    ("microsecond", "duration"),
    ("mile", "length"),
    ("mile-scandinavian", "length"),
    ("milliliter", "volume"),
    ("millimeter", "length"),
    ("millisecond", "duration"),
    ("minute", "duration"),
    ("month", "duration"),
    ("nanosecond", "duration"),
    ("ounce", "mass"),
    ("percent", "concentr"),
    ("petabyte", "digital"),
    ("pound", "mass"),
    ("second", "duration"),
    ("stone", "mass"),
    ("terabit", "digital"),
    ("terabyte", "digital"),
    ("week", "duration"),
    ("yard", "length"),
    ("year", "duration"),
];

/// The `X-per-Y` units ICU has names of their own for, and their category.
const BUILT_IN_PER: [(&str, &str); 5] = [
    ("kilometer-per-hour", "speed"),
    ("liter-per-kilometer", "consumption"),
    ("meter-per-second", "speed"),
    ("mile-per-gallon", "consumption"),
    ("mile-per-hour", "speed"),
];

fn category(unit: &str) -> Option<&'static str> {
    UNITS
        .iter()
        .chain(BUILT_IN_PER.iter())
        .find(|(u, _)| *u == unit)
        .map(|(_, c)| *c)
}

fn sanctioned(unit: &str) -> bool {
    UNITS.iter().any(|(u, _)| *u == unit)
}

/// `IsWellFormedUnitIdentifier`: a sanctioned unit, or two joined by `-per-`.
pub fn is_well_formed(unit: &str) -> bool {
    sanctioned(unit)
        || unit
            .split_once("-per-")
            .is_some_and(|(a, b)| sanctioned(a) && sanctioned(b))
}

/// `unitDisplay`.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Width {
    Short,
    Narrow,
    Long,
}

impl Width {
    fn table(self) -> &'static str {
        match self {
            Width::Short => "unitsShort",
            Width::Narrow => "unitsNarrow",
            Width::Long => "units",
        }
    }
}

/// What ICU reads for one simple unit: a pattern for each plural form, and its `per` pattern.
#[derive(Default, Clone)]
struct Data {
    forms: Vec<(Plural, String)>,
    per: Option<String>,
}

impl Data {
    fn form(&self, p: Plural) -> Option<&str> {
        self.forms.iter().find(|(f, _)| *f == p).map(|(_, s)| s.as_str())
    }
}

/// `getMeasureData`: the unit's table in the width asked for, through the locale's chain; then, for long and
/// narrow, the short table for what is still missing.
fn measure_data(locale: &str, unit: &str, width: Width) -> Result<Data, String> {
    let category = category(unit).ok_or("a unit with no category")?;
    let mut data = Data::default();
    let mut fill = |path: String| -> Result<(), String> {
        for t in icu_data::tables("unit", locale, &path)? {
            for (key, value) in t.entries() {
                let Some(text) = value.string() else { continue };
                if key == "per" {
                    data.per.get_or_insert(text);
                } else if let Some(p) = Plural::named(&key) {
                    if data.form(p).is_none() {
                        data.forms.push((p, text));
                    }
                }
            }
        }
        Ok(())
    };
    fill(format!("{}/{category}/{unit}", width.table()))?;
    if width != Width::Short {
        fill(format!("unitsShort/{category}/{unit}"))?;
    }
    Ok(data)
}

/// A pattern with `{0}` put in `{0}` of another: `{0} per hour` around `{0} kilometers`.
fn wrap(outer: &str, inner: &str) -> String {
    outer.replacen("{0}", inner, 1)
}

/// The text of a pattern without its placeholders, trimmed, as `getTextWithNoArguments().trim()` gives it.
fn without_arguments(pattern: &str) -> String {
    let mut out = String::new();
    let mut rest = pattern;
    while let Some(i) = rest.find('{') {
        out.push_str(&rest[..i]);
        rest = match rest[i..].find('}') {
            Some(j) => &rest[i + j + 1..],
            None => "",
        };
    }
    out.push_str(rest);
    out.trim_matches(|c: char| c.is_whitespace()).to_string()
}

/// A unit's pattern for each plural form.
pub type Patterns = Vec<(Plural, String)>;

/// A locale, a unit and a width.
type Key = (String, String, u8);

/// The patterns a unit is written with in a locale and width, one for each plural form ICU has (`{0} km`), or
/// why it cannot be written.
pub fn patterns(locale: &str, unit: &str, width: Width) -> Result<Patterns, String> {
    static CACHE: OnceLock<Mutex<HashMap<Key, Patterns>>> = OnceLock::new();
    let key = (locale.to_string(), unit.to_string(), width as u8);
    let cache = CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    if let Some(p) = cache.lock().map_err(|e| e.to_string())?.get(&key) {
        return Ok(p.clone());
    }
    let made = if category(unit).is_some() {
        measure_data(locale, unit, width)?.forms
    } else {
        let (top, bottom) = unit.split_once("-per-").ok_or("a unit that is not one")?;
        let numerator = measure_data(locale, top, width)?;
        let denominator = measure_data(locale, bottom, width)?;
        let per = match denominator.per {
            Some(p) => p,
            None => {
                let compound = icu_data::lookup("unit", locale, &format!("{}/compound/per", width.table()))?
                    .and_then(|r| r.string())
                    .ok_or("a unit pattern for per")?;
                let one = denominator
                    .form(Plural::One)
                    .or_else(|| denominator.form(Plural::Other))
                    .ok_or("a unit with no name")?;
                compound.replacen("{1}", &without_arguments(one), 1)
            }
        };
        numerator.forms.iter().map(|(p, f)| (*p, wrap(&per, f))).collect()
    };
    if made.iter().all(|(p, _)| *p != Plural::Other) {
        return Err(format!("the unit {unit}, which ICU has no name for here"));
    }
    cache.lock().map_err(|e| e.to_string())?.insert(key, made.clone());
    Ok(made)
}
