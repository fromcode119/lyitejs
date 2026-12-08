//! Time zones as ICU 78 keeps them: the zoneinfo64 transitions with a final recurring rule (OlsonTimeZone and
//! SimpleTimeZone), zone names as V8 canonicalises them, and the metazone a zone is in at a given time.

use super::intl_tz_data as data;
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::OnceLock;

const DAY: i64 = 86_400_000;

/// A recurring daylight-saving rule: ICU's SimpleTimeZone, its rules already decoded.
#[derive(Clone, Copy)]
struct Rule {
    raw: i32,
    start: Edge,
    end: Edge,
    savings: i32,
    use_daylight: bool,
}

#[derive(Clone, Copy, PartialEq)]
enum Mode {
    Dom,
    DowInMonth,
    DowGeDom,
    DowLeDom,
}

#[derive(Clone, Copy)]
struct Edge {
    month: i32,
    day: i32,
    dow: i32,
    time: i32,
    /// 0 wall, 1 standard, 2 UTC.
    time_mode: i32,
    mode: Mode,
}

fn decode_edge(month: i32, mut day: i32, mut dow: i32, time: i32, time_mode: i32) -> Edge {
    let mut mode = Mode::Dom;
    if day != 0 && dow != 0 {
        if dow > 0 {
            mode = Mode::DowInMonth;
        } else {
            dow = -dow;
            if day > 0 {
                mode = Mode::DowGeDom;
            } else {
                day = -day;
                mode = Mode::DowLeDom;
            }
        }
    }
    Edge {
        month,
        day,
        dow,
        time,
        time_mode,
        mode,
    }
}

pub fn is_leap(y: i64) -> bool {
    y % 4 == 0 && (y % 100 != 0 || y % 400 == 0)
}

pub fn month_length(y: i64, m: i64) -> i64 {
    const L: [i64; 12] = [31, 28, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31];
    if m == 1 && is_leap(y) {
        29
    } else {
        L[m as usize]
    }
}

/// Days since 1970-01-01 → (year, month 0-11, day 1-31, weekday 1-7 with Sunday 1), proleptic Gregorian.
pub fn day_to_fields(days: i64) -> (i64, i64, i64, i64) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    let dow = (days + 4).rem_euclid(7) + 1;
    (y, m - 1, d, dow)
}

pub fn fields_to_day(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 1 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = if m > 1 { m - 2 } else { m + 10 };
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

impl Rule {
    fn compare(&self, m: CompareAt, delta: i32, e: &Edge) -> i32 {
        let CompareAt {
            mut month,
            month_len,
            prev_month_len,
            mut dom,
            mut dow,
            mut millis,
        } = m;
        millis += delta as i64;
        while millis >= DAY {
            millis -= DAY;
            dom += 1;
            dow = 1 + (dow % 7);
            if dom > month_len {
                dom = 1;
                month += 1;
            }
        }
        while millis < 0 {
            millis += DAY;
            dom -= 1;
            dow = 1 + ((dow + 5) % 7);
            if dom < 1 {
                dom = prev_month_len;
                month -= 1;
            }
        }
        if month < e.month as i64 {
            return -1;
        }
        if month > e.month as i64 {
            return 1;
        }
        let mut rule_day = e.day as i64;
        if rule_day > month_len {
            rule_day = month_len;
        }
        let rd = e.dow as i64;
        let rule_dom = match e.mode {
            Mode::Dom => rule_day,
            Mode::DowInMonth => {
                if rule_day > 0 {
                    1 + (rule_day - 1) * 7 + (7 + rd - (dow - dom + 1)) % 7
                } else {
                    month_len + (rule_day + 1) * 7 - (7 + (dow + month_len - dom) - rd) % 7
                }
            }
            Mode::DowGeDom => rule_day + (49 + rd - rule_day - dow + dom) % 7,
            Mode::DowLeDom => rule_day - (49 - rd + rule_day + dow - dom) % 7,
        };
        if dom < rule_dom {
            return -1;
        }
        if dom > rule_dom {
            return 1;
        }
        let rule_ms = e.time as i64;
        (millis > rule_ms) as i32 - (millis < rule_ms) as i32
    }

    /// `SimpleTimeZone::getOffset` for a local standard time given as fields.
    fn offset_at(&self, year: i64, at: CompareAt) -> i32 {
        if !self.use_daylight || year < 1 {
            return self.raw;
        }
        let southern = self.start.month > self.end.month;
        let start_delta = if self.start.time_mode == 2 { -self.raw } else { 0 };
        let start = self.compare(at, start_delta, &self.start);
        let mut end = 0;
        if southern != (start >= 0) {
            let delta = match self.end.time_mode {
                0 => self.savings,
                2 => -self.raw,
                _ => 0,
            };
            end = self.compare(at, delta, &self.end);
        }
        let in_dst = if southern {
            start >= 0 || end < 0
        } else {
            start >= 0 && end < 0
        };
        if in_dst {
            self.raw + self.savings
        } else {
            self.raw
        }
    }

    /// `TimeZone::getOffset(date, false)`: raw and DST offset at a UTC time.
    fn offsets(&self, utc: i64) -> (i32, i32) {
        let local = utc + self.raw as i64;
        let days = local.div_euclid(DAY);
        let millis = local.rem_euclid(DAY);
        let (y, m, d, dow) = day_to_fields(days);
        let prev = if m == 0 { 31 } else { month_length(y, m - 1) };
        let at = CompareAt {
            month: m,
            month_len: month_length(y, m),
            prev_month_len: prev,
            dom: d,
            dow,
            millis,
        };
        let total = self.offset_at(y, at);
        (self.raw, total - self.raw)
    }
}

#[derive(Clone, Copy)]
struct CompareAt {
    month: i64,
    month_len: i64,
    prev_month_len: i64,
    dom: i64,
    dow: i64,
    millis: i64,
}

/// One zone of zoneinfo64.
pub struct Zone {
    /// Raw and DST offsets of each type, in seconds.
    types: Vec<(i32, i32)>,
    /// Transition times in seconds.
    trans: Vec<i64>,
    map: Vec<u8>,
    rule: Option<(Rule, i64)>,
}

fn b36(s: &str) -> i64 {
    match s.strip_prefix('-') {
        Some(r) => -i64::from_str_radix(r, 36).unwrap_or(0),
        None => i64::from_str_radix(s, 36).unwrap_or(0),
    }
}

fn zone_lines() -> &'static HashMap<&'static str, &'static str> {
    static MAP: OnceLock<HashMap<&'static str, &'static str>> = OnceLock::new();
    MAP.get_or_init(|| {
        let mut m: HashMap<&'static str, &'static str> = data::ZONES
            .lines()
            .filter_map(|l| Some((l.split('\t').next()?, l)))
            .collect();
        let links: Vec<(&'static str, &'static str)> = data::LINKS.lines().filter_map(|l| l.split_once(' ')).collect();
        for (alias, target) in links {
            if let Some(line) = m.get(target).copied() {
                m.insert(alias, line);
            }
        }
        m
    })
}

fn rule(name: &str, raw: i32) -> Option<Rule> {
    let line = data::RULES.lines().find(|l| l.split(' ').next() == Some(name))?;
    let v: Vec<i32> = line
        .split(' ')
        .nth(1)?
        .split(',')
        .filter_map(|x| x.parse().ok())
        .collect();
    if v.len() != 11 {
        return None;
    }
    let savings = v[10] * 1000;
    let start = decode_edge(v[0], v[1], v[2], v[3] * 1000, v[4]);
    let end = decode_edge(v[5], v[6], v[7], v[8] * 1000, v[9]);
    let use_daylight = v[1] != 0 && v[6] != 0;
    Some(Rule {
        raw: raw * 1000,
        start,
        end,
        savings: if use_daylight && savings == 0 {
            3_600_000
        } else {
            savings
        },
        use_daylight,
    })
}

thread_local! {
    static ZONES: RefCell<HashMap<&'static str, Rc<Zone>>> = RefCell::new(HashMap::new());
}

/// The zone of an ICU zone ID (exact case), following links.
pub fn zone(id: &str) -> Option<Rc<Zone>> {
    let (key, line) = zone_lines().get_key_value(id)?;
    if let Some(z) = ZONES.with(|c| c.borrow().get(key).cloned()) {
        return Some(z);
    }
    let f: Vec<&str> = line.split('\t').collect();
    let offsets: Vec<i64> = f
        .get(1)
        .unwrap_or(&"")
        .split(',')
        .filter(|s| !s.is_empty())
        .map(b36)
        .collect();
    let types = offsets
        .chunks(2)
        .map(|c| (c[0] as i32, *c.get(1).unwrap_or(&0) as i32))
        .collect();
    let mut at = 0;
    let trans = f
        .get(2)
        .unwrap_or(&"")
        .split(',')
        .filter(|s| !s.is_empty())
        .map(|d| {
            at += b36(d);
            at
        })
        .collect();
    let hex = f.get(3).unwrap_or(&"");
    let map = (0..hex.len() / 2)
        .filter_map(|i| u8::from_str_radix(&hex[i * 2..i * 2 + 2], 16).ok())
        .collect();
    let rule = f.get(4).filter(|s| !s.is_empty()).and_then(|s| {
        let mut p = s.split(',');
        let name = p.next()?;
        let raw: i32 = p.next()?.parse().ok()?;
        let year: i64 = p.next()?.parse().ok()?;
        Some((rule(name, raw)?, fields_to_day(year, 0, 1) * DAY))
    });
    let z = Rc::new(Zone {
        types,
        trans,
        map,
        rule,
    });
    ZONES.with(|c| c.borrow_mut().insert(key, z.clone()));
    Some(z)
}

impl Zone {
    /// Raw and DST offsets in milliseconds at a UTC time in milliseconds.
    pub fn offsets(&self, utc: f64) -> (i32, i32) {
        let ms = utc as i64;
        if let Some((rule, start)) = &self.rule {
            if utc >= *start as f64 {
                return rule.offsets(ms);
            }
        }
        let sec = (utc / 1000.0).floor() as i64;
        let initial = self.types.first().copied().unwrap_or((0, 0));
        let ty = if self.trans.is_empty() || sec < self.trans[0] {
            initial
        } else {
            let i = self.trans.iter().rposition(|&t| sec >= t).unwrap_or(0);
            let t = self.map.get(i).copied().unwrap_or(0) as usize;
            self.types.get(t).copied().unwrap_or(initial)
        };
        (ty.0 * 1000, ty.1 * 1000)
    }
}

/// A time zone a formatter can be in.
#[derive(Clone)]
pub enum Tz {
    /// An ICU zone: its ID as ICU names it and its data.
    Zone(&'static str, Rc<Zone>),
    /// A fixed offset in minutes (`GMT+05:30`).
    Fixed(i32),
}

impl Tz {
    pub fn utc() -> Tz {
        let (id, _) = zone_lines().get_key_value("UTC").expect("UTC");
        Tz::Zone(id, zone("UTC").expect("UTC"))
    }

    /// The total offset in milliseconds at a UTC time, and whether it is daylight time.
    pub fn offset(&self, utc: f64) -> (i32, i32) {
        match self {
            Tz::Zone(_, z) => z.offsets(utc),
            Tz::Fixed(m) => (m * 60_000, 0),
        }
    }

    /// The ICU ID: `GMT+05:30` for a fixed offset.
    pub fn id(&self) -> String {
        match self {
            Tz::Zone(id, _) => id.to_string(),
            Tz::Fixed(0) => "GMT".to_string(),
            Tz::Fixed(m) => format!(
                "GMT{}{:02}:{:02}",
                if *m < 0 { '-' } else { '+' },
                m.abs() / 60,
                m.abs() % 60
            ),
        }
    }

    /// What `resolvedOptions().timeZone` answers.
    pub fn resolved(&self) -> String {
        match self {
            Tz::Fixed(0) => "+00:00".to_string(),
            Tz::Fixed(_) => self.id()[3..].to_string(),
            Tz::Zone(id, _) => {
                let r = resolved_name(id);
                if r == "Etc/UTC" || r == "Etc/GMT" {
                    "UTC".to_string()
                } else {
                    r.to_string()
                }
            }
        }
    }
}

fn resolved_name(id: &'static str) -> &'static str {
    static MAP: OnceLock<HashMap<&'static str, &'static str>> = OnceLock::new();
    MAP.get_or_init(|| data::RESOLVED.lines().filter_map(|l| l.split_once(' ')).collect())
        .get(id)
        .copied()
        .unwrap_or(id)
}

/// The canonical ICU zone ID: what a name resolves to, before V8 turns `Etc/UTC` into `UTC`.
pub fn canonical_id(id: &'static str) -> &'static str {
    resolved_name(id)
}

/// `GetOffsetTimeZone`: `+hh`, `+hhmm` or `+hh:mm` (also with `-` or U+2212), in minutes.
fn offset_zone(text: &str) -> Option<Option<i32>> {
    let c: Vec<char> = text.chars().collect();
    if c.len() < 3 {
        return None;
    }
    let sign = match c[0] {
        '+' => 1,
        '-' | '\u{2212}' => -1,
        _ => return None,
    };
    let digit = |ch: char| ch.to_digit(10).map(|d| d as i32);
    let (h0, h1) = (c[1], c[2]);
    let hours_ok = (('0'..='1').contains(&h0) && h1.is_ascii_digit()) || (h0 == '2' && ('0'..='3').contains(&h1));
    if !hours_ok {
        return Some(None);
    }
    let hours = digit(h0)? * 10 + digit(h1)?;
    if c.len() == 3 {
        return Some(Some(sign * hours * 60));
    }
    let mut p = 3;
    if c[p] == ':' {
        p += 1;
    }
    if c.len() - p != 2 {
        return Some(None);
    }
    let (m0, m1) = (c[p], c[p + 1]);
    if ('0'..='5').contains(&m0) && m1.is_ascii_digit() {
        return Some(Some(sign * (hours * 60 + digit(m0)? * 10 + digit(m1)?)));
    }
    Some(None)
}

fn title_case(input: &str) -> String {
    let mut out = String::new();
    let mut word = 0;
    for ch in input.chars() {
        if ch.is_ascii_alphabetic() {
            out.push(if word == 0 {
                ch.to_ascii_uppercase()
            } else {
                ch.to_ascii_lowercase()
            });
            word += 1;
        } else if ch == '_' || ch == '-' || ch == '/' {
            if word == 2 {
                let tail = &out[out.len() - 2..];
                if tail == "Of" || tail == "Es" || tail == "Au" {
                    let lower = tail.to_ascii_lowercase();
                    out.truncate(out.len() - 2);
                    out.push_str(&lower);
                }
            }
            out.push(ch);
            word = 0;
        } else {
            return String::new();
        }
    }
    out
}

fn gmt_id(input: &str) -> String {
    let b = input.as_bytes();
    let ret = "Etc/GMT";
    match b.len() {
        8 if b[7] == b'0' => format!("{ret}0"),
        9 if (b[7] == b'+' || b[7] == b'-') && b[8].is_ascii_digit() => {
            format!("{ret}{}{}", b[7] as char, b[8] as char)
        }
        10 if (b[7] == b'+' || b[7] == b'-') && b[8] == b'1' && (b'0'..=b'4').contains(&b[9]) => {
            format!("{ret}{}", &input[7..10])
        }
        _ => String::new(),
    }
}

/// `JSDateTimeFormat::CanonicalizeTimeZoneID`: the case ICU expects.
fn canonicalize_case(input: &str) -> String {
    let upper = input.to_ascii_uppercase();
    let b = upper.as_bytes();
    if b.len() == 3 {
        return if upper == "GMT" { "UTC".to_string() } else { upper };
    }
    if b.len() == 7 && b[3].is_ascii_digit() {
        return upper;
    }
    if b.len() > 3 {
        if upper.starts_with("ETC") {
            if upper == "ETC/UTC" || upper == "ETC/GMT" || upper == "ETC/UCT" {
                return "UTC".to_string();
            }
            if upper.starts_with("ETC/GMT") {
                return gmt_id(input);
            }
        } else if upper.starts_with("GMT") {
            if upper == "GMT0" || upper == "GMT+0" || upper == "GMT-0" {
                return "UTC".to_string();
            }
        } else if upper.starts_with("US/") {
            let mut t = title_case(input);
            if t.len() >= 2 {
                t.replace_range(1..2, "S");
            }
            return t;
        } else if let Some(rest) = upper.strip_prefix("SYSTEMV/") {
            return format!("SystemV/{rest}");
        }
    }
    const SPECIAL: [&str; 16] = [
        "America/Argentina/ComodRivadavia",
        "America/Knox_IN",
        "Antarctica/DumontDUrville",
        "Antarctica/McMurdo",
        "Australia/ACT",
        "Australia/LHI",
        "Australia/NSW",
        "Brazil/DeNoronha",
        "Chile/EasterIsland",
        "GB",
        "GB-Eire",
        "Mexico/BajaNorte",
        "Mexico/BajaSur",
        "NZ",
        "NZ-CHAT",
        "W-SU",
    ];
    if let Some(s) = SPECIAL.iter().find(|s| s.to_ascii_uppercase() == upper) {
        return s.to_string();
    }
    title_case(input)
}

/// `JSDateTimeFormat::CreateTimeZone`: `None` is a RangeError.
pub fn parse(text: &str) -> Option<Tz> {
    match offset_zone(text) {
        Some(Some(m)) => return Some(Tz::Fixed(m)),
        Some(None) => return None,
        None => {}
    }
    let id = canonicalize_case(text);
    let (key, _) = zone_lines().get_key_value(id.as_str())?;
    if *key == "Etc/Unknown" || *key == "Factory" {
        return None;
    }
    Some(Tz::Zone(key, zone(key)?))
}

/// The time zone names `Intl.supportedValuesOf("timeZone")` lists.
#[allow(dead_code)]
pub fn supported() -> impl Iterator<Item = &'static str> {
    data::SUPPORTED.split(' ')
}

/// The `zone region` lines of every zone name.
pub fn region_lines() -> std::str::Lines<'static> {
    data::REGIONS.lines()
}

/// Whether an ID is the canonical name of its zone.
pub fn is_canonical(id: &'static str) -> bool {
    resolved_name(id) == id
}

/// The region a zone belongs to (`001` for none).
pub fn region(id: &str) -> Option<&'static str> {
    data::REGIONS
        .lines()
        .find_map(|l| l.split_once(' ').filter(|(n, _)| *n == id).map(|(_, r)| r))
}

/// The metazone a zone (canonical ID) is in at a UTC time.
pub fn metazone(id: &str, utc: f64) -> Option<&'static str> {
    static MAP: OnceLock<HashMap<&'static str, &'static str>> = OnceLock::new();
    let line = MAP
        .get_or_init(|| data::METAZONES.lines().filter_map(|l| l.split_once('\t')).collect())
        .get(id)?;
    let minutes = (utc / 60_000.0).floor() as i64;
    line.split('|').find_map(|e| {
        let mut p = e.split(',');
        let mz = p.next()?;
        match (p.next(), p.next()) {
            (Some(from), Some(to)) => {
                let (from, to): (i64, i64) = (from.parse().ok()?, to.parse().ok()?);
                (minutes >= from && minutes < to).then_some(mz)
            }
            _ => Some(mz),
        }
    })
}

/// The zone standing for a metazone in a region, else for the world.
pub fn metazone_zone(mz: &str, region: &str) -> Option<&'static str> {
    static MAP: OnceLock<HashMap<&'static str, &'static str>> = OnceLock::new();
    let line = MAP
        .get_or_init(|| {
            data::METAZONE_ZONES
                .lines()
                .filter_map(|l| l.split_once('\t'))
                .collect()
        })
        .get(mz)?;
    let find = |r: &str| line.split('|').find_map(|e| e.strip_prefix(r)?.strip_prefix('='));
    find(region).or_else(|| find("001"))
}
