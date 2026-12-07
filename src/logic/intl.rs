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
