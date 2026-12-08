//! Date ranges as ICU 78's DateIntervalFormat writes them for `formatRange`: the interval patterns of the locale's
//! data matched to the formatter's skeleton, the fallback `{0} – {1}` when none fits, and the spans that tell V8 which
//! part belongs to the start, the end or both.

use super::intl_date::{self as engine, DateLocale, Generator, Moment, Part};
use std::rc::Rc;

/// The interval patterns of a locale, in the order ICU's hash table gives them back.
pub struct IntervalInfo {
    fallback: String,
    later_first: bool,
    /// Each skeleton and its patterns by calendar field index (era, year, month, date, AM/PM, hour, minute).
    skeletons: Vec<(String, [Option<String>; 7])>,
}

const ERA: usize = 0;
const YEAR: usize = 1;
const MONTH: usize = 2;
const DATE: usize = 3;
const AM_PM: usize = 4;
const HOUR: usize = 5;
const MINUTE: usize = 6;
const SECOND: usize = 7;
const MILLISECOND: usize = 8;

/// The pattern letter of each calendar field, as `fgCalendarFieldToPatternLetter` has it.
const FIELD_LETTER: [char; 7] = ['G', 'y', 'M', 'd', 'a', 'h', 'm'];
/// `fgCalendarFieldToLevel` of each field index.
const FIELD_LEVEL: [i32; 9] = [0, 10, 20, 30, 40, 50, 60, 70, 80];

fn letter_field(c: char) -> Option<usize> {
    Some(match c {
        'G' => ERA,
        'y' => YEAR,
        'M' => MONTH,
        'd' => DATE,
        'a' | 'B' => AM_PM,
        'h' | 'H' => HOUR,
        'm' => MINUTE,
        _ => return None,
    })
}

/// ICU's string hash of a UTF-16 key.
fn hash_of(s: &str) -> i32 {
    let units: Vec<u16> = s.encode_utf16().collect();
    let len = units.len() as i32;
    let inc = ((len - 32) / 32 + 1).max(1) as usize;
    let mut h: u32 = 0;
    let mut i = 0;
    while i < units.len() {
        h = h.wrapping_mul(37).wrapping_add(u32::from(units[i]));
        i += inc;
    }
    let h = h as i32;
    if h == 0 {
        1
    } else {
        h
    }
}

const PRIMES: [i32; 12] = [7, 13, 31, 61, 127, 251, 509, 1021, 2039, 4093, 8191, 16381];

/// `uhash` with string keys: open addressing, double hashing, grown past half full. Only puts, never removes.
struct Hash {
    prime: usize,
    slots: Vec<Option<(i32, usize)>>,
    count: usize,
}

impl Hash {
    fn new() -> Hash {
        Hash {
            prime: 4,
            slots: vec![None; PRIMES[4] as usize],
            count: 0,
        }
    }

    fn find(&self, hash: i32, key: usize, keys: &[String]) -> usize {
        let len = self.slots.len() as i32;
        let h = hash & 0x7FFF_FFFF;
        let start = (h ^ 0x400_0000) % len;
        let mut i = start;
        let mut jump = 0;
        loop {
            match self.slots[i as usize] {
                None => return i as usize,
                Some((th, k)) if th == h && keys[k] == keys[key] => return i as usize,
                _ => {}
            }
            if jump == 0 {
                jump = h % (len - 1) + 1;
            }
            i = (i + jump) % len;
            if i == start {
                return i as usize;
            }
        }
    }

    fn put(&mut self, key: usize, keys: &[String]) {
        let high = (self.slots.len() as f32 * 0.5) as usize;
        if self.count > high && self.prime + 1 < PRIMES.len() {
            let old = std::mem::take(&mut self.slots);
            self.prime += 1;
            self.slots = vec![None; PRIMES[self.prime] as usize];
            self.count = 0;
            for e in old.iter().rev().flatten() {
                let at = self.find(e.0, e.1, keys);
                self.slots[at] = Some(*e);
                self.count += 1;
            }
        }
        let h = hash_of(&keys[key]) & 0x7FFF_FFFF;
        let at = self.find(h, key, keys);
        if self.slots[at].is_none() {
            self.slots[at] = Some((h, key));
            self.count += 1;
        }
    }

    fn order(&self) -> Vec<usize> {
        self.slots.iter().flatten().map(|e| e.1).collect()
    }
}

impl IntervalInfo {
    /// The interval data of a locale: the fallback, then `skeleton\u{3}letter+pattern…` in the sink's order.
    pub fn of(fallback: &str, entries: &[&str]) -> IntervalInfo {
        let mut keys: Vec<String> = Vec::new();
        let mut patterns: Vec<[Option<String>; 7]> = Vec::new();
        for e in entries {
            let mut parts = e.split('\u{3}');
            let Some(skel) = parts.next() else {
                continue;
            };
            let mut p: [Option<String>; 7] = Default::default();
            let mut any = false;
            for lp in parts {
                let mut c = lp.chars();
                let Some(f) = c.next().and_then(letter_field) else {
                    continue;
                };
                if p[f].is_none() {
                    p[f] = Some(c.as_str().to_string());
                    any = true;
                }
            }
            // A skeleton enters the table with its first pattern.
            if any {
                keys.push(skel.to_string());
                patterns.push(p);
            }
        }
        // The table built as the sink fills it, then copied (as V8's clone of the formatter copies it).
        let mut first = Hash::new();
        for k in 0..keys.len() {
            first.put(k, &keys);
        }
        let mut copy = Hash::new();
        for k in first.order() {
            copy.put(k, &keys);
        }
        let skeletons = copy
            .order()
            .into_iter()
            .map(|k| (keys[k].clone(), patterns[k].clone()))
            .collect();
        let later_first = match (fallback.find("{0}"), fallback.find("{1}")) {
            (Some(a), Some(b)) => b < a,
            _ => false,
        };
        IntervalInfo {
            fallback: fallback.to_string(),
            later_first,
            skeletons,
        }
    }

    fn pattern(&self, skeleton: &str, field: usize) -> Option<&str> {
        if field >= 7 {
            return None;
        }
        self.skeletons
            .iter()
            .find(|(s, _)| s == skeleton)
            .and_then(|(_, p)| p[field].as_deref())
    }

    /// `getBestSkeleton`: the closest skeleton and how it differs (0 same, 1 widths, 2 only z/v h/K H/k, -1 fields).
    fn best_skeleton(&self, skeleton: &str) -> (Option<String>, i8) {
        let replaced = skeleton.contains(['z', 'k', 'K', 'a', 'b']);
        let input: String = if replaced {
            skeleton
                .chars()
                .filter_map(|c| match c {
                    'z' => Some('v'),
                    'k' => Some('H'),
                    'K' => Some('h'),
                    'a' | 'b' => None,
                    c => Some(c),
                })
                .collect()
        } else {
            skeleton.to_string()
        };
        let widths = parse_skeleton(&input);
        let mut best_distance = i32::MAX;
        let mut best: Option<&str> = None;
        let mut info: i8 = 0;
        for (s, _) in &self.skeletons {
            let w = parse_skeleton(s);
            let mut distance = 0;
            let mut difference: i8 = 1;
            for i in 0..58 {
                let (a, b) = (widths[i], w[i]);
                if a == b {
                    continue;
                }
                if a == 0 || b == 0 {
                    difference = -1;
                    distance += 0x1000;
                } else if i as u8 + b'A' == b'M' && ((a <= 2 && b > 2) || (a > 2 && b <= 2)) {
                    distance += 0x100;
                } else {
                    distance += (a - b).abs();
                }
            }
            if distance < best_distance {
                best = Some(s);
                best_distance = distance;
                info = difference;
            }
            if distance == 0 {
                info = 0;
                break;
            }
        }
        if replaced && info != -1 {
            info = 2;
        }
        (best.map(str::to_string), info)
    }
}

fn parse_skeleton(s: &str) -> [i32; 58] {
    let mut w = [0; 58];
    for c in s.chars() {
        if ('A'..='z').contains(&c) {
            w[c as usize - 'A' as usize] += 1;
        }
    }
    w
}

#[derive(Clone, Default)]
struct PatternInfo {
    first: String,
    second: String,
    later_first: bool,
}

/// A DateIntervalFormat for one formatter.
pub struct IntervalFormat {
    /// The pattern of its own date format: the best pattern for the skeleton.
    pattern: String,
    patterns: [PatternInfo; 9],
    date_pattern: Option<String>,
    time_pattern: Option<String>,
    date_time: Option<String>,
    fallback: String,
}

fn level_of(c: char) -> i32 {
    match c {
        'G' | 'g' | 'l' | 'V' | 'X' | 'Z' | 'O' | 'v' | 'x' | 'z' => 0,
        'y' | 'Y' | 'U' | 'r' | 'u' => 10,
        'M' | 'L' | 'D' | 'Q' | 'q' | 'w' => 20,
        'E' | 'F' | 'W' | 'c' | 'd' | 'e' => 30,
        'A' | 'a' => 40,
        'H' | 'K' | 'h' | 'k' => 50,
        'm' => 60,
        's' => 70,
        'S' => 80,
        _ => -1,
    }
}

fn is_syntax(c: char) -> bool {
    c.is_ascii_alphabetic()
}

/// `SimpleDateFormat::isFieldUnitIgnored`.
fn field_unit_ignored(pattern: &str, field: usize) -> bool {
    let field_level = FIELD_LEVEL[field];
    let c: Vec<char> = pattern.chars().collect();
    let mut quoted = false;
    let mut prev = '\0';
    let mut count = 0;
    let mut i = 0;
    while i < c.len() {
        let ch = c[i];
        if ch != prev && count > 0 {
            if field_level <= level_of(prev) {
                return false;
            }
            count = 0;
        }
        if ch == '\'' {
            if i + 1 < c.len() && c[i + 1] == '\'' {
                i += 1;
            } else {
                quoted = !quoted;
            }
        } else if !quoted && is_syntax(ch) {
            prev = ch;
            count += 1;
        }
        i += 1;
    }
    if count > 0 && field_level <= level_of(prev) {
        return false;
    }
    true
}

/// `splitPatternInto2Part`.
fn split_point(p: &str) -> usize {
    let c: Vec<char> = p.chars().collect();
    let mut seen = [false; 58];
    let mut quoted = false;
    let mut prev = '\0';
    let mut count = 0usize;
    let mut found = false;
    let mut i = 0;
    while i < c.len() {
        let ch = c[i];
        if ch != prev && count > 0 {
            let k = prev as usize - 'A' as usize;
            if !seen[k] {
                seen[k] = true;
            } else {
                found = true;
                break;
            }
            count = 0;
        }
        if ch == '\'' {
            if i + 1 < c.len() && c[i + 1] == '\'' {
                i += 1;
            } else {
                quoted = !quoted;
            }
        } else if !quoted && ch.is_ascii_alphabetic() {
            prev = ch;
            count += 1;
        }
        i += 1;
    }
    if count > 0 && !found && !seen[prev as usize - 'A' as usize] {
        count = 0;
    }
    i - count
}

fn char_split(p: &str, at: usize) -> (String, String) {
    let c: Vec<char> = p.chars().collect();
    (
        c[..at.min(c.len())].iter().collect(),
        c[at.min(c.len())..].iter().collect(),
    )
}

/// `findReplaceInPattern`: outside quoted text only.
fn replace_unquoted(p: &str, from: &str, to: &str) -> String {
    let mut out = String::new();
    let mut rest = p;
    while let Some(q) = rest.find('\'') {
        let after = &rest[q + 1..];
        let end = after.find('\'').map_or(rest.len(), |e| q + 1 + e + 1);
        out.push_str(&rest[..q].replace(from, to));
        out.push_str(&rest[q..end]);
        rest = &rest[end..];
    }
    out.push_str(&rest.replace(from, to));
    out
}

/// `adjustFieldWidth`.
fn adjust_width(input: &str, best: &str, pattern: &str, info: i8, suppress_period: bool) -> String {
    let mut p = pattern.to_string();
    let iw = parse_skeleton(input);
    let mut bw = parse_skeleton(best);
    if suppress_period {
        for f in ["\u{a0}a", "\u{202f}a", "a\u{a0}", "a\u{202f}", "a"] {
            p = replace_unquoted(&p, f, "");
        }
        p = replace_unquoted(&p, "  ", " ");
        p = p.trim().to_string();
    }
    if info == 2 {
        if input.contains('z') {
            p = replace_unquoted(&p, "v", "z");
        }
        if input.contains('K') {
            p = replace_unquoted(&p, "h", "K");
        }
        if input.contains('k') {
            p = replace_unquoted(&p, "H", "k");
        }
        if input.contains('b') {
            p = replace_unquoted(&p, "a", "b");
        }
    }
    let idx = |c: char| c as usize - 'A' as usize;
    if p.contains('a') && bw[idx('a')] == 0 {
        bw[idx('a')] = 1;
    }
    if p.contains('b') && bw[idx('b')] == 0 {
        bw[idx('b')] = 1;
    }
    let mut c: Vec<char> = p.chars().collect();
    let mut quoted = false;
    let mut prev = '\0';
    let mut count = 0usize;
    let mut i = 0;
    let widen = |prev: char, count: usize| -> usize {
        let s = if prev == 'L' { 'M' } else { prev };
        let field = bw[idx(s)] as usize;
        let wanted = iw[idx(s)] as usize;
        if field == count && wanted > field {
            wanted - field
        } else {
            0
        }
    };
    while i < c.len() {
        let ch = c[i];
        if ch != prev && count > 0 {
            let more = widen(prev, count);
            for _ in 0..more {
                c.insert(i, prev);
            }
            i += more;
            count = 0;
        }
        if ch == '\'' {
            if i + 1 < c.len() && c[i + 1] == '\'' {
                i += 1;
            } else {
                quoted = !quoted;
            }
        } else if !quoted && ch.is_ascii_alphabetic() {
            prev = ch;
            count += 1;
        }
        i += 1;
    }
    if count > 0 {
        let more = widen(prev, count);
        for _ in 0..more {
            c.push(prev);
        }
    }
    c.into_iter().collect()
}

/// `getDateTimeSkeleton`: the date and time skeletons and their normalized forms.
fn date_time_skeleton(s: &str) -> (String, String, String, String) {
    let (mut date, mut ndate, mut time, mut ntime) = (String::new(), String::new(), String::new(), String::new());
    let (mut e, mut d, mut m_, mut y, mut mi, mut v, mut z) = (0, 0, 0, 0, 0, 0, 0);
    let mut hour = '\0';
    for ch in s.chars() {
        match ch {
            'E' => {
                date.push(ch);
                e += 1;
            }
            'd' => {
                date.push(ch);
                d += 1;
            }
            'M' => {
                date.push(ch);
                m_ += 1;
            }
            'y' => {
                date.push(ch);
                y += 1;
            }
            'G' | 'Y' | 'u' | 'Q' | 'q' | 'L' | 'l' | 'W' | 'w' | 'D' | 'F' | 'g' | 'e' | 'c' | 'U' | 'r' => {
                ndate.push(ch);
                date.push(ch);
            }
            'h' | 'H' | 'k' | 'K' => {
                time.push(ch);
                if hour == '\0' {
                    hour = ch;
                }
            }
            'm' => {
                time.push(ch);
                mi += 1;
            }
            'z' => {
                z += 1;
                time.push(ch);
            }
            'v' => {
                v += 1;
                time.push(ch);
            }
            'a' | 'V' | 'Z' | 'j' | 's' | 'S' | 'A' | 'b' | 'B' => {
                time.push(ch);
                ntime.push(ch);
            }
            _ => {}
        }
    }
    for _ in 0..y {
        ndate.push('y');
    }
    if m_ > 0 {
        if m_ < 3 {
            ndate.push('M');
        } else {
            for _ in 0..m_.min(5) {
                ndate.push('M');
            }
        }
    }
    if e > 0 {
        if e <= 3 {
            ndate.push('E');
        } else {
            for _ in 0..e.min(6) {
                ndate.push('E');
            }
        }
    }
    if d > 0 {
        ndate.push('d');
    }
    if hour != '\0' {
        ntime.push(hour);
    }
    if mi > 0 {
        ntime.push('m');
    }
    if z > 0 {
        ntime.push('z');
    }
    if v > 0 {
        ntime.push('v');
    }
    (date, ndate, time, ntime)
}

impl IntervalFormat {
    /// `DateIntervalFormat::createInstance(skeleton, locale)` with the generator of the locale (its hour cycle set).
    pub fn new(skeleton: &str, g: &Generator, info: &IntervalInfo, date_time: &str) -> IntervalFormat {
        let best = |s: &str| g.best_pattern(s, false);
        let mut f = IntervalFormat {
            pattern: best(skeleton),
            patterns: Default::default(),
            date_pattern: None,
            time_pattern: None,
            date_time: None,
            fallback: info.fallback.clone(),
        };
        for p in &mut f.patterns {
            p.later_first = info.later_first;
        }
        let converted = f.normalize_hour(skeleton, g);
        let (date, ndate, time, ntime) = date_time_skeleton(&converted);
        if !time.is_empty() && !date.is_empty() && date_time.chars().count() >= 3 {
            f.date_time = Some(date_time.to_string());
        }
        let found = f.separate(&ndate, &ntime, &date, &time, info, skeleton, g);
        let short_date = "yMd";
        if !found {
            if !time.is_empty() && date.is_empty() {
                f.time_only_fallbacks(short_date, &time, g, info);
            }
            return f;
        }
        if time.is_empty() {
        } else if date.is_empty() {
            f.time_only_fallbacks(short_date, &time, g, info);
        } else {
            let mut s = skeleton.to_string();
            for (field, letter) in [(DATE, 'd'), (MONTH, 'M'), (YEAR, 'y'), (ERA, 'G')] {
                if !date.contains(letter) {
                    s.insert(0, letter);
                    f.patterns[field] = PatternInfo {
                        first: String::new(),
                        second: best(&s),
                        later_first: info.later_first,
                    };
                }
            }
            let Some(dt) = f.date_time.clone() else {
                return f;
            };
            let date_pattern = best(&date);
            for field in [AM_PM, HOUR, MINUTE] {
                let p = &f.patterns[field];
                if !p.first.is_empty() {
                    let time_interval = format!("{}{}", p.first, p.second);
                    let combined = engine::simple_format(&dt, &[&time_interval, &date_pattern]);
                    let later = p.later_first;
                    f.set_pattern(field, &combined, later);
                }
            }
        }
        f
    }

    fn time_only_fallbacks(&mut self, short_date: &str, time: &str, g: &Generator, info: &IntervalInfo) {
        let s = format!("{short_date}{time}");
        let pattern = g.best_pattern(&s, false);
        for field in [DATE, MONTH, YEAR] {
            self.patterns[field] = PatternInfo {
                first: String::new(),
                second: pattern.clone(),
                later_first: info.later_first,
            };
        }
        let pattern = g.best_pattern(&format!("G{s}"), false);
        self.patterns[ERA] = PatternInfo {
            first: String::new(),
            second: pattern,
            later_first: info.later_first,
        };
    }

    /// `normalizeHourMetacharacters`.
    fn normalize_hour(&self, skeleton: &str, g: &Generator) -> String {
        let c: Vec<char> = skeleton.chars().collect();
        let (mut hour, mut period) = ('\0', '\0');
        let (mut hs, mut hl, mut ps, mut pl) = (0usize, 0usize, 0usize, 0usize);
        for (i, &ch) in c.iter().enumerate() {
            if matches!(ch, 'j' | 'J' | 'C' | 'h' | 'H' | 'k' | 'K') {
                if hour == '\0' {
                    hour = ch;
                    hs = i;
                }
                hl += 1;
            } else if matches!(ch, 'a' | 'b' | 'B') {
                if period == '\0' {
                    period = ch;
                    ps = i;
                }
                pl += 1;
            } else if hour != '\0' && period != '\0' {
                break;
            }
        }
        if hour == '\0' {
            return skeleton.to_string();
        }
        let mut converted = g.best_pattern(&hour.to_string(), false);
        while let Some(q) = converted.find('\'') {
            let end = converted[q + 1..].find('\'').map_or(q, |e| q + 1 + e);
            converted.replace_range(q..=end, "");
        }
        let mut hour_char = 'H';
        if converted.contains('h') {
            hour_char = 'h';
        } else if converted.contains('K') {
            hour_char = 'K';
        } else if converted.contains('k') {
            hour_char = 'k';
        }
        if converted.contains('b') {
            period = 'b';
        } else if converted.contains('B') {
            period = 'B';
        } else if period == '\0' {
            period = 'a';
        }
        let mut replacement = hour_char.to_string();
        if hour_char != 'H' && hour_char != 'k' {
            let n = if pl >= 5 || hl >= 5 {
                5
            } else if pl >= 3 || hl >= 3 {
                3
            } else {
                1
            };
            for _ in 0..n {
                replacement.push(period);
            }
        }
        let mut out: Vec<char> = c.clone();
        out.splice(hs..hs + hl, replacement.chars());
        let ps = if ps > hs {
            (ps as isize + replacement.chars().count() as isize - hl as isize) as usize
        } else {
            ps
        };
        if pl > 0 {
            out.drain(ps..ps + pl);
        }
        out.into_iter().collect()
    }

    fn set_pattern(&mut self, field: usize, pattern: &str, later_first: bool) {
        let (mut order, mut p) = (later_first, pattern);
        if let Some(r) = pattern.strip_prefix("latestFirst:") {
            order = true;
            p = r;
        } else if let Some(r) = pattern.strip_prefix("earliestFirst:") {
            order = false;
            p = r;
        }
        let (first, second) = char_split(p, split_point(p));
        self.patterns[field] = PatternInfo {
            first,
            second,
            later_first: order,
        };
    }

    /// `setSeparateDateTimePtn`.
    #[allow(clippy::too_many_arguments)]
    fn separate(
        &mut self,
        ndate: &str,
        ntime: &str,
        date: &str,
        time: &str,
        info: &IntervalInfo,
        full: &str,
        g: &Generator,
    ) -> bool {
        let skeleton = if ntime.is_empty() { ndate } else { ntime };
        let (best, mut info_diff) = info.best_skeleton(skeleton);
        let Some(mut best) = best else {
            return false;
        };
        if !date.is_empty() {
            self.date_pattern = Some(g.best_pattern(date, false));
        }
        if !time.is_empty() {
            self.time_pattern = Some(g.best_pattern(time, false));
        }
        if info_diff == -1 {
            return false;
        }
        let suppress = full.contains('J');
        let mut skeleton = skeleton.to_string();
        if ntime.is_empty() {
            let mut ext = (String::new(), String::new());
            self.interval(DATE, &skeleton, &best, info_diff, Some(&mut ext), info, suppress);
            let extended = self.interval(MONTH, &skeleton, &best, info_diff, Some(&mut ext), info, suppress);
            if extended {
                skeleton = ext.0.clone();
                best = ext.1.clone();
            }
            self.interval(YEAR, &skeleton, &best, info_diff, Some(&mut ext), info, suppress);
            self.interval(ERA, &skeleton, &best, info_diff, Some(&mut ext), info, suppress);
        } else {
            self.interval(MINUTE, &skeleton, &best, info_diff, None, info, suppress);
            self.interval(HOUR, &skeleton, &best, info_diff, None, info, suppress);
            self.interval(AM_PM, &skeleton, &best, info_diff, None, info, suppress);
        }
        info_diff = 0;
        let _ = info_diff;
        true
    }

    /// `setIntervalPattern(field, skeleton, bestSkeleton, differenceInfo, extended…)`.
    #[allow(clippy::too_many_arguments)]
    fn interval(
        &mut self,
        field: usize,
        skeleton: &str,
        best: &str,
        mut diff: i8,
        mut extended: Option<&mut (String, String)>,
        info: &IntervalInfo,
        suppress: bool,
    ) -> bool {
        let mut best = best.to_string();
        let mut pattern = info.pattern(&best, field).map(str::to_string);
        if pattern.is_none() {
            if field_unit_ignored(&best, field) {
                return false;
            }
            if field == AM_PM {
                if let Some(p) = info.pattern(&best, HOUR) {
                    let adjusted = adjust_width(skeleton, &best, p, diff, suppress);
                    self.set_pattern(field, &adjusted, info.later_first);
                }
                return false;
            }
            let letter = FIELD_LETTER[field];
            if let Some(ext) = extended.as_deref_mut() {
                ext.0 = format!("{letter}{skeleton}");
                ext.1 = format!("{letter}{best}");
                pattern = info.pattern(&ext.1, field).map(str::to_string);
                if pattern.is_none() && diff == 0 {
                    let (tmp, d) = info.best_skeleton(&ext.1);
                    diff = d;
                    if let Some(t) = tmp.filter(|_| d != -1) {
                        pattern = info.pattern(&t, field).map(str::to_string);
                        best = t;
                    }
                }
            }
        }
        let Some(pattern) = pattern else {
            return false;
        };
        if diff != 0 || suppress {
            let adjusted = adjust_width(skeleton, &best, &pattern, diff, suppress);
            self.set_pattern(field, &adjusted, info.later_first);
        } else {
            self.set_pattern(field, &pattern, info.later_first);
        }
        extended.is_some_and(|e| !e.0.is_empty())
    }
}

/// Where a part of a range comes from.
pub type Source = &'static str;

fn calendar_fields(m: &Moment) -> [i64; 9] {
    [
        m.era,
        m.year,
        m.month,
        m.day,
        i64::from(m.hour >= 12),
        m.hour % 12,
        m.minute,
        m.second,
        m.millisecond,
    ]
}

/// The pieces a range is written from: each with the pattern character of its field (or none for literal text)
/// and which date it is of.
type Pieces = Vec<(Part, Option<char>)>;
/// Pieces tagged with the side of the range (0, 1 or both) they came from.
type Tagged = Vec<(Part, Option<char>, u8)>;

impl IntervalFormat {
    /// `formatImpl` with V8's reading of the spans: `None` when the range is one date (V8 then writes that date).
    pub fn format(
        &self,
        from: &Moment,
        to: &Moment,
        write: &dyn Fn(&str, &Moment) -> Result<Pieces, String>,
    ) -> Result<Option<Vec<(Part, Source)>>, String> {
        let (a, b) = (calendar_fields(from), calendar_fields(to));
        let Some(field) = (0..9).find(|&i| a[i] != b[i]) else {
            return Ok(None);
        };
        let same_day = field >= AM_PM;
        let p = &self.patterns[field];
        let mut out: Tagged = Vec::new();
        let mut push = |pieces: Pieces, which: u8, out: &mut Tagged| {
            for (part, c) in pieces {
                out.push((part, c, which));
            }
        };
        let literal = |s: &str| -> Pieces {
            if s.is_empty() {
                vec![]
            } else {
                vec![(
                    Part {
                        kind: "literal",
                        text: s.to_string(),
                    },
                    None,
                )]
            }
        };
        if p.first.is_empty() && p.second.is_empty() {
            if field_unit_ignored(&self.pattern, field) {
                return Ok(None);
            }
            self.fallback_format(from, to, same_day, &self.pattern, write, &mut out, &mut push, &literal)?;
        } else if p.first.is_empty() {
            self.fallback_format(from, to, same_day, &p.second, write, &mut out, &mut push, &literal)?;
        } else {
            let (first, second) = if p.later_first { (to, from) } else { (from, to) };
            push(write(&p.first, first)?, 0, &mut out);
            if !p.second.is_empty() {
                push(write(&p.second, second)?, 1, &mut out);
            }
            let _ = &literal;
        }
        Ok(Some(spans(out)))
    }

    #[allow(clippy::too_many_arguments)]
    fn fallback_format(
        &self,
        from: &Moment,
        to: &Moment,
        same_day: bool,
        pattern: &str,
        write: &dyn Fn(&str, &Moment) -> Result<Pieces, String>,
        out: &mut Tagged,
        push: &mut dyn FnMut(Pieces, u8, &mut Tagged),
        literal: &dyn Fn(&str) -> Pieces,
    ) -> Result<(), String> {
        let range =
            |pat: &str, out: &mut Tagged, push: &mut dyn FnMut(Pieces, u8, &mut Tagged)| -> Result<(), String> {
                let (body, o0, o1) = without_arguments(&self.fallback);
                if o0 < o1 {
                    push(literal(&body[..o0]), 2, out);
                    push(write(pat, from)?, 0, out);
                    push(literal(&body[o0..o1]), 2, out);
                    push(write(pat, to)?, 1, out);
                    push(literal(&body[o1..]), 2, out);
                } else {
                    push(literal(&body[..o1]), 2, out);
                    push(write(pat, to)?, 1, out);
                    push(literal(&body[o1..o0]), 2, out);
                    push(write(pat, from)?, 0, out);
                    push(literal(&body[o0..]), 2, out);
                }
                Ok(())
            };
        match (same_day, &self.date_pattern, &self.time_pattern, &self.date_time) {
            (true, Some(dp), Some(tp), Some(dt)) => {
                let (body, o0, o1) = without_arguments(dt);
                if o0 < o1 {
                    push(literal(&body[..o0]), 2, out);
                    range(tp, out, push)?;
                    push(literal(&body[o0..o1]), 2, out);
                    push(write(dp, from)?, 2, out);
                    push(literal(&body[o1..]), 2, out);
                } else {
                    push(literal(&body[..o1]), 2, out);
                    push(write(dp, from)?, 2, out);
                    push(literal(&body[o1..o0]), 2, out);
                    range(tp, out, push)?;
                    push(literal(&body[o0..]), 2, out);
                }
            }
            _ => range(pattern, out, push)?,
        }
        Ok(())
    }
}

/// `SimpleFormatter::getTextWithNoArguments` for two arguments: the text and where `{0}` and `{1}` were (bytes).
fn without_arguments(pattern: &str) -> (String, usize, usize) {
    let marked = engine::simple_format(pattern, &["\u{e000}", "\u{e001}"]);
    let o0 = marked.find('\u{e000}').unwrap_or(0);
    let o1 = marked.find('\u{e001}').unwrap_or(0);
    let body = marked.replace(['\u{e000}', '\u{e001}'], "");
    let (o0, o1) = if o0 < o1 { (o0, o1 - 3) } else { (o0 - 3, o1) };
    (body, o0, o1)
}

/// `addOverlapSpans` and V8's source of each part: the first and second occurrences of fields that repeat.
fn spans(pieces: Tagged) -> Vec<(Part, Source)> {
    // Merge adjacent literals, as the text V8 reads has them as one run between fields.
    let mut merged: Vec<(Part, Option<char>)> = Vec::new();
    for (p, c, _) in pieces {
        if p.text.is_empty() {
            continue;
        }
        match merged.last_mut() {
            Some((last, None)) if c.is_none() && p.kind == "literal" => last.text.push_str(&p.text),
            _ => merged.push((p, c)),
        }
    }
    let n = merged.len();
    let mut s1: Option<(usize, usize)> = None;
    let mut s2: Option<(usize, usize)> = None;
    let widen = |s: &mut Option<(usize, usize)>, i: usize| {
        *s = Some(match *s {
            None => (i, i),
            Some((a, b)) => (a.min(i), b.max(i)),
        });
    };
    for i in 0..n {
        let Some(f1) = merged[i].1 else {
            continue;
        };
        if let Some(j) = (i + 1..n).find(|&j| merged[j].1 == Some(f1)) {
            widen(&mut s1, i);
            widen(&mut s2, j);
        }
    }
    merged
        .into_iter()
        .enumerate()
        .map(|(i, (p, _))| {
            let within = |s: Option<(usize, usize)>| s.is_some_and(|(a, b)| i >= a && i <= b);
            let source = if within(s1) {
                "startRange"
            } else if within(s2) {
                "endRange"
            } else {
                "shared"
            };
            (p, source)
        })
        .collect()
}

thread_local! {
    static INFOS: std::cell::RefCell<std::collections::HashMap<(&'static str, u8), Rc<IntervalInfo>>> =
        Default::default();
}

/// The interval data of a locale's calendar.
pub fn info(l: &DateLocale) -> Rc<IntervalInfo> {
    let key = (l.tag, l.calendar as u8);
    if let Some(i) = INFOS.with(|c| c.borrow().get(&key).cloned()) {
        return i;
    }
    let (fallback, entries) = l.intervals();
    let i = Rc::new(IntervalInfo::of(fallback, &entries));
    INFOS.with(|c| c.borrow_mut().insert(key, i.clone()));
    i
}

#[allow(dead_code)]
const _UNUSED: [usize; 2] = [SECOND, MILLISECOND];
