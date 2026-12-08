//! Time zone names as ICU 78's TimeZoneFormat writes them: specific names (`z`, `zzzz`), generic names (`v`,
//! `vvvv`) with their location and partial location forms, and the localized GMT offset (`O`, `OOOO`) every other
//! form falls back to. Region names, which the location forms use, are kept here too.

use super::intl_number as numbers;
use super::intl_tz::{self as tz, Tz};
use super::intl_zone_data as data;
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::OnceLock;

pub type Unsupported = String;

fn key_index() -> &'static HashMap<&'static str, u16> {
    static MAP: OnceLock<HashMap<&'static str, u16>> = OnceLock::new();
    MAP.get_or_init(|| {
        data::ZONE_KEYS
            .split(' ')
            .enumerate()
            .map(|(i, k)| (k, i as u16))
            .collect()
    })
}

fn lines(table: &'static str) -> HashMap<&'static str, &'static str> {
    table
        .lines()
        .filter_map(|l| {
            let (tag, rest) = l.split_once('\t')?;
            Some((tag, rest))
        })
        .collect()
}

fn zone_lines() -> &'static HashMap<&'static str, &'static str> {
    static MAP: OnceLock<HashMap<&'static str, &'static str>> = OnceLock::new();
    MAP.get_or_init(|| lines(data::ZONE_NAMES))
}

fn region_lines() -> &'static HashMap<&'static str, &'static str> {
    static MAP: OnceLock<HashMap<&'static str, &'static str>> = OnceLock::new();
    MAP.get_or_init(|| lines(data::REGION_NAMES))
}

fn chain(tag: &'static str) -> Vec<&'static str> {
    let mut out = vec![tag];
    while let Some(p) = numbers::parent_tag(out[out.len() - 1]) {
        out.push(p);
    }
    out
}

/// The zone names of a locale, its parents' merged in.
pub struct ZoneNames {
    tag: &'static str,
    /// GMT, hour, GMT zero, region, region standard, region daylight, fallback.
    formats: [&'static str; 7],
    names: HashMap<(u16, u8), &'static str>,
}

const DEFAULT_FORMATS: [&str; 7] = [
    "GMT{0}",
    "+HH:mm;-HH:mm",
    "GMT",
    "{0}",
    "{0} (+0)",
    "{0} (+1)",
    "{1} ({0})",
];

thread_local! {
    static NAMES: RefCell<HashMap<&'static str, Rc<ZoneNames>>> = RefCell::new(HashMap::new());
    static REGIONS: RefCell<HashMap<&'static str, Rc<HashMap<&'static str, &'static str>>>> =
        RefCell::new(HashMap::new());
}

/// The zone names of an available locale.
pub fn names(tag: &'static str) -> Rc<ZoneNames> {
    if let Some(n) = NAMES.with(|c| c.borrow().get(tag).cloned()) {
        return n;
    }
    let mut formats: [&'static str; 7] = [""; 7];
    let mut names: HashMap<(u16, u8), &'static str> = HashMap::new();
    for t in chain(tag) {
        let Some(line) = zone_lines().get(t) else {
            continue;
        };
        let (fmts, entries) = line.split_once('\t').unwrap_or((line, ""));
        for (slot, f) in formats.iter_mut().zip(fmts.split('|')) {
            if slot.is_empty() {
                *slot = f;
            }
        }
        for e in entries.split('|').filter(|e| !e.is_empty()) {
            let at = e.find(|c: char| !c.is_ascii_digit()).unwrap_or(e.len());
            let (Ok(i), Some(field)) = (e[..at].parse::<u16>(), e.as_bytes().get(at)) else {
                continue;
            };
            names.entry((i, *field)).or_insert(&e[at + 1..]);
        }
    }
    for (slot, d) in formats.iter_mut().zip(DEFAULT_FORMATS) {
        if slot.is_empty() {
            *slot = d;
        }
    }
    let n = Rc::new(ZoneNames { tag, formats, names });
    NAMES.with(|c| c.borrow_mut().insert(tag, n.clone()));
    n
}

/// The key of a zone (`Europe:Sofia`) or metazone (`meta:Europe_Eastern`).
fn key(name: &str) -> Option<u16> {
    key_index().get(name).copied()
}

impl ZoneNames {
    fn get(&self, key_name: &str, field: u8) -> Option<&'static str> {
        let k = key(key_name)?;
        self.names.get(&(k, field)).copied().filter(|s| !s.is_empty())
    }

    fn zone_name(&self, id: &str, field: u8) -> Option<&'static str> {
        self.get(&id.replace('/', ":"), field)
    }

    fn metazone_name(&self, mz: &str, field: u8) -> Option<&'static str> {
        self.get(&format!("meta:{mz}"), field)
    }

    /// `getExemplarLocationName`: the locale's city name, else the last part of the ID.
    fn exemplar(&self, id: &str) -> Option<String> {
        if let Some(n) = self.zone_name(id, b'e') {
            return Some(n.to_string());
        }
        if id.starts_with("Etc/") || id.starts_with("SystemV/") || id.contains("Riyadh8") {
            return None;
        }
        let (_, last) = id.rsplit_once('/')?;
        Some(last.replace('_', " "))
    }

    /// `getDisplayName`: the zone's own name, else its metazone's at that time.
    fn display(&self, id: &str, field: u8, utc: f64) -> Option<&'static str> {
        self.zone_name(id, field)
            .or_else(|| tz::metazone(id, utc).and_then(|mz| self.metazone_name(mz, field)))
    }

    fn target_region(&self) -> &'static str {
        if let Some(r) = self.tag.split('-').skip(1).find(|p| {
            (p.len() == 2 && p.bytes().all(|b| b.is_ascii_uppercase()))
                || (p.len() == 3 && p.bytes().all(|b| b.is_ascii_digit()))
        }) {
            return r;
        }
        static MAP: OnceLock<HashMap<&'static str, &'static str>> = OnceLock::new();
        MAP.get_or_init(|| {
            data::LIKELY_REGIONS
                .split(' ')
                .filter_map(|e| e.split_once('='))
                .collect()
        })
        .get(self.tag)
        .copied()
        .unwrap_or("")
    }

    /// The localized GMT format of an offset in milliseconds.
    pub fn gmt(&self, offset: i32, short: bool, digits: Option<&[char]>) -> String {
        let (prefix, suffix) = self.formats[0].split_once("{0}").unwrap_or(("GMT", ""));
        let (pos, neg) = self.formats[1].split_once(';').unwrap_or(("+HH:mm", "-HH:mm"));
        let (positive, abs) = if offset < 0 { (false, -offset) } else { (true, offset) };
        let h = abs / 3_600_000;
        let mi = abs % 3_600_000 / 60_000;
        let s = abs % 60_000 / 1000;
        let hm = if positive { pos } else { neg };
        let pattern = if s != 0 {
            expand(hm)
        } else if mi != 0 || !short {
            hm.to_string()
        } else {
            truncate(hm)
        };
        let digit = |n: i32, min: usize| -> String {
            let text = if min == 2 { format!("{n:02}") } else { n.to_string() };
            match digits {
                Some(d) => text.chars().map(|c| d[c.to_digit(10).unwrap_or(0) as usize]).collect(),
                None => text,
            }
        };
        let mut out = prefix.to_string();
        let c: Vec<char> = pattern.chars().collect();
        let mut i = 0;
        let mut quoted = false;
        while i < c.len() {
            let ch = c[i];
            if ch == '\'' {
                if i + 1 < c.len() && c[i + 1] == '\'' {
                    out.push('\'');
                    i += 2;
                    continue;
                }
                quoted = !quoted;
                i += 1;
                continue;
            }
            if !quoted && matches!(ch, 'H' | 'm' | 's') {
                let mut j = i;
                while j < c.len() && c[j] == ch {
                    j += 1;
                }
                out.push_str(&match ch {
                    'H' => digit(h, if short { 1 } else { 2 }),
                    'm' => digit(mi, 2),
                    _ => digit(s, 2),
                });
                i = j;
                continue;
            }
            out.push(ch);
            i += 1;
        }
        out.push_str(suffix);
        out
    }

    /// `getGenericLocationName`: the country's name when the zone is its only or primary zone, else the city.
    fn location(&self, id: &str) -> Option<String> {
        let country = tz::region(id).filter(|r| *r != "001")?;
        let place = if is_primary(id, country) {
            region_name(self.tag, country)
        } else {
            self.exemplar(id)?
        };
        Some(super::intl_date::simple_format(self.formats[3], &[&place]))
    }

    fn partial_location(&self, id: &str, mz: &str, mz_name: &str) -> String {
        let location = match tz::region(id).filter(|r| *r != "001") {
            Some(country) => {
                if tz::metazone_zone(mz, country) == Some(id) {
                    region_name(self.tag, country)
                } else {
                    self.exemplar(id).unwrap_or_default()
                }
            }
            None => self.exemplar(id).unwrap_or_else(|| id.to_string()),
        };
        super::intl_date::simple_format(self.formats[6], &[&location, mz_name])
    }

    /// `formatGenericNonLocationName`.
    fn generic_non_location(&self, zone: &tz::Zone, id: &str, long: bool, utc: f64) -> Option<String> {
        let (gen, std) = if long { (b'G', b'L') } else { (b'g', b's') };
        if let Some(n) = self.zone_name(id, gen) {
            return Some(n.to_string());
        }
        let mz = tz::metazone(id, utc)?;
        let (raw, sav) = zone.offsets(utc);
        let mut name: Option<String> = None;
        if sav == 0 && !daylight_near(zone, utc) {
            if let Some(s) = self.display(id, std, utc) {
                let generic = self.metazone_name(mz, gen).unwrap_or("");
                if s.to_lowercase() != generic.to_lowercase() {
                    name = Some(s.to_string());
                }
            }
        }
        if name.is_none() {
            let mz_name = self.metazone_name(mz, gen)?;
            let golden = tz::metazone_zone(mz, self.target_region());
            match golden {
                Some(g) if g != id => {
                    let gz = tz::zone(g)?;
                    let (raw1, sav1) = local_offsets(&gz, utc + raw as f64 + sav as f64);
                    name = Some(if raw != raw1 || sav != sav1 {
                        self.partial_location(id, mz, mz_name)
                    } else {
                        mz_name.to_string()
                    });
                }
                _ => name = Some(mz_name.to_string()),
            }
        }
        name
    }
}

const DST_CHECK: f64 = 184.0 * 86_400_000.0;

/// Whether daylight time ends within 184 days before, or starts within 184 days after.
fn daylight_near(zone: &tz::Zone, utc: f64) -> bool {
    let day = 86_400_000.0;
    let mut t = utc - DST_CHECK;
    while t <= utc + DST_CHECK {
        if zone.offsets(t).1 != 0 {
            return true;
        }
        t += day;
    }
    false
}

/// Offsets of a zone at a local wall time, as ICU's `getOffset(date, local = true)` reads one: the time taken as
/// standard time first, and again less the daylight saving found, so a time skipped or repeated by a change to or
/// from daylight time is standard time.
fn local_offsets(zone: &tz::Zone, local: f64) -> (i32, i32) {
    let raw = zone.offsets(local).0;
    let (r, d) = zone.offsets(local - raw as f64);
    if d == 0 {
        return (r, d);
    }
    zone.offsets(local - raw as f64 - d as f64)
}

fn is_primary(id: &str, country: &str) -> bool {
    static COUNTS: OnceLock<HashMap<&'static str, usize>> = OnceLock::new();
    let counts = COUNTS.get_or_init(|| {
        let mut m: HashMap<&'static str, usize> = HashMap::new();
        for l in tz::region_lines() {
            if let Some((zone, region)) = l.split_once(' ') {
                if tz::is_canonical(zone) {
                    *m.entry(region).or_insert(0) += 1;
                }
            }
        }
        m
    });
    if counts.get(country).copied().unwrap_or(0) == 1 {
        return true;
    }
    data::PRIMARY_ZONES
        .split(' ')
        .filter_map(|e| e.split_once('='))
        .any(|(r, z)| r == country && z == id)
}

fn expand(hm: &str) -> String {
    let Some(mm) = hm.find("mm") else {
        return hm.to_string();
    };
    let sep = match hm[..mm].rfind('H') {
        Some(h) => &hm[h + 1..mm],
        None => "",
    };
    format!("{}{}ss{}", &hm[..mm + 2], sep, &hm[mm + 2..])
}

fn truncate(hm: &str) -> String {
    let Some(mm) = hm.find("mm") else {
        return hm.to_string();
    };
    match hm[..mm].rfind("HH") {
        Some(h) => hm[..h + 2].to_string(),
        None => match hm[..mm].rfind('H') {
            Some(h) => hm[..h + 1].to_string(),
            None => hm.to_string(),
        },
    }
}

/// The name of a region in a locale: the code itself when the locale has none.
pub fn region_name(tag: &'static str, code: &str) -> String {
    let map = REGIONS.with(|c| c.borrow().get(tag).cloned()).unwrap_or_else(|| {
        let mut m: HashMap<&'static str, &'static str> = HashMap::new();
        for t in chain(tag) {
            if let Some(line) = region_lines().get(t) {
                for e in line.split('|') {
                    if let Some((k, v)) = e.split_once('=') {
                        m.entry(k).or_insert(v);
                    }
                }
            }
        }
        let m = Rc::new(m);
        REGIONS.with(|c| c.borrow_mut().insert(tag, m.clone()));
        m
    });
    match map.get(code) {
        Some(v) if !v.is_empty() => v.to_string(),
        _ => code.to_string(),
    }
}

/// A time zone field of a pattern: the character, its count, the moment's UTC time and total offset.
#[allow(clippy::too_many_arguments)]
pub fn zone_text(
    tag: &'static str,
    zone: &Tz,
    ch: char,
    count: usize,
    utc: f64,
    offset: i32,
    dst: i32,
    digits: Option<&[char]>,
) -> Result<String, Unsupported> {
    let n = names(tag);
    let (id, z) = match zone {
        // V8 hands ICU `UTC` for every name of UTC; ICU's canonical ID of it is `Etc/UTC`.
        Tz::Zone("UTC", z) => (Some("Etc/UTC"), Some(z)),
        Tz::Zone(id, z) => (Some(tz::canonical_id(id)), Some(z)),
        Tz::Fixed(_) => (None, None),
    };
    let short = match (ch, count) {
        ('z', 1..=3) | ('O', 1) | ('v', 1) => true,
        ('z', _) | ('O', 4) | ('v', 4) => false,
        _ => return Err(format!("the pattern field {}", ch.to_string().repeat(count))),
    };
    let name: Option<String> = match (ch, id) {
        ('z', Some(id)) => {
            let field = match (short, dst != 0) {
                (true, false) => b's',
                (true, true) => b'd',
                (false, false) => b'L',
                (false, true) => b'D',
            };
            n.display(id, field, utc).map(str::to_string)
        }
        ('v', Some(id)) => z
            .and_then(|z| n.generic_non_location(z, id, !short, utc))
            .or_else(|| n.location(id)),
        _ => None,
    };
    Ok(name.unwrap_or_else(|| n.gmt(offset, short, digits)))
}
