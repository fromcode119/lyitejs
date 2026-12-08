//! A JavaScript pattern read with JavaScript's grammar and written in the syntax of Rust's `regex`.
//!
//! Whether a pattern is valid is decided by the ECMAScript engine's own parser, so every early error JavaScript
//! has is a `SyntaxError` here too. A valid pattern is then translated piece by piece: character classes become
//! explicit ranges, so `.`, `\s`, `\w` and the classes of a case-insensitive pattern mean exactly what they mean
//! in JavaScript, and `\p{…}` takes its code points from the same Unicode data the ECMAScript engine has.
//! What the linear engine cannot express at all (lookaround, back-references, classes of strings) is marked, and
//! what it can only approximate (the line anchors of a multiline pattern) is marked too.

use crate::logic::jstr::Str;
use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};

/// Named groups: each name once, in the order it first appears, with the numbers of the groups that carry it.
pub type GroupNames = Vec<(Str, Vec<usize>)>;

/// Code point ranges, sorted and disjoint, ends included.
pub type Set = Vec<(u32, u32)>;

const MAX: u32 = 0x10FFFF;

/// A pattern in Rust's syntax, with what JavaScript needs to know about its groups.
pub struct Translated {
    pub rust: String,
    /// It needs an ECMAScript engine: lookaround, a back-reference, or a class of strings.
    pub backtracks: bool,
    /// The translation is close but not exact (`^` and `$` of a multiline pattern).
    pub approximate: bool,
    /// The names of named groups, each once in the order they first appear, with the groups that carry it.
    pub names: GroupNames,
    /// The pattern as the ECMAScript engine should read it, when that differs from the source: a back-reference
    /// to a name two groups share is spelled as references to both (only one of them can have taken part).
    pub backtracking_source: Option<String>,
}

/// JavaScript's flags: each of `dgimsuvy` at most once, and not both `u` and `v`.
pub fn check_flags(flags: &str) -> Result<(), String> {
    let mut seen = 0u32;
    for c in flags.chars() {
        let Some(i) = "dgimsuvy".find(c) else {
            return Err(format!("Invalid flags supplied to RegExp constructor '{flags}'"));
        };
        if seen & (1 << i) != 0 {
            return Err(format!("Invalid flags supplied to RegExp constructor '{flags}'"));
        }
        seen |= 1 << i;
    }
    if flags.contains('u') && flags.contains('v') {
        return Err(format!("Invalid flags supplied to RegExp constructor '{flags}'"));
    }
    Ok(())
}

/// The flags the ECMAScript engine itself reads.
pub fn engine_flags(flags: &str) -> String {
    flags
        .chars()
        .filter(|c| matches!(c, 'i' | 'm' | 's' | 'u' | 'v'))
        .collect()
}

/// Whether `src` is a valid pattern with `flags`, by JavaScript's grammar and early errors.
pub fn validate(src: &str, flags: &str) -> Result<(), String> {
    check_flags(flags)?;
    regress::Regex::with_flags(src, engine_flags(flags).as_str())
        .map(|_| ())
        .map_err(|e| format!("Invalid regular expression: /{src}/{flags}: {e}"))
}

/// A valid pattern (see `validate`) in Rust's syntax. With `max_out`, a translation that grows past that many
/// bytes is abandoned as soon as it does (classes are written out, so a short pattern can make a long one).
pub fn translate(src: &str, flags: &str, max_out: Option<usize>) -> Result<Translated, String> {
    let c: Vec<char> = src.chars().collect();
    let unicode = flags.contains('u') || flags.contains('v');
    let (groups, names) = scan_groups(&c);
    let mut t = Tr {
        c,
        i: 0,
        unicode,
        sets: flags.contains('v'),
        ic: flags.contains('i'),
        ml: flags.contains('m'),
        dot: flags.contains('s'),
        frames: Vec::new(),
        alt_nullable: true,
        groups,
        seen: 0,
        names,
        out: String::with_capacity(src.len() + 16),
        backtracks: false,
        approximate: false,
        respelled: Vec::new(),
        max_out: max_out.unwrap_or(usize::MAX),
    };
    // With `u` or `v`, JavaScript folds case by Unicode's simple case folding, which is what Rust's `regex` does.
    // Without them it folds by `toUpperCase`, which this translation spells out in each class instead.
    if t.ic && unicode {
        t.out.push_str("(?i)");
    }
    t.run();
    if t.out.len() > t.max_out {
        return Err(format!(
            "regular expression /{src}/{flags} built from data: its translation is larger than {} bytes",
            t.max_out
        ));
    }
    let backtracking_source = (!t.respelled.is_empty()).then(|| {
        let mut out = String::new();
        let mut at = 0;
        for (start, end, with) in &t.respelled {
            out.extend(&t.c[at..*start]);
            out.push_str(with);
            at = *end;
        }
        out.extend(&t.c[at..]);
        out
    });
    Ok(Translated {
        rust: t.out,
        backtracks: t.backtracks,
        approximate: t.approximate,
        names: t.names,
        backtracking_source,
    })
}

/// How many capturing groups there are, and the names of named ones with their group numbers.
fn scan_groups(c: &[char]) -> (usize, GroupNames) {
    let mut n = 0;
    let mut names: GroupNames = Vec::new();
    let mut depth = 0usize;
    let mut i = 0;
    while i < c.len() {
        match c[i] {
            '\\' => i += 1,
            '[' => depth += 1,
            ']' if depth > 0 => depth -= 1,
            '(' if depth == 0 => {
                if c.get(i + 1) != Some(&'?') {
                    n += 1;
                } else if c.get(i + 2) == Some(&'<') && !matches!(c.get(i + 3), Some('=' | '!')) {
                    n += 1;
                    let (name, end) = group_name(c, i + 3);
                    match names.iter_mut().find(|(k, _)| **k == *name) {
                        Some((_, v)) => v.push(n),
                        None => names.push((Str::from(name), vec![n])),
                    }
                    i = end;
                }
            }
            _ => {}
        }
        i += 1;
    }
    (n, names)
}

/// The name of a group or a back-reference that starts at `at`, its `\u` escapes decoded, and where its `>` is.
fn group_name(c: &[char], mut at: usize) -> (String, usize) {
    let mut name = String::new();
    let mut pending: Option<u32> = None;
    while at < c.len() && c[at] != '>' {
        let cp = if c[at] == '\\' && c.get(at + 1) == Some(&'u') {
            let (v, len) = if c.get(at + 2) == Some(&'{') {
                let end = c[at..].iter().position(|&x| x == '}').map_or(c.len(), |p| p + at);
                (hex(&c[at + 3..end]).unwrap_or(0xFFFD), end + 1 - at)
            } else {
                (hex(&c[at + 2..(at + 6).min(c.len())]).unwrap_or(0xFFFD), 6)
            };
            at += len;
            v
        } else {
            at += 1;
            c[at - 1] as u32
        };
        if let Some(hi) = pending.take() {
            if (0xDC00..=0xDFFF).contains(&cp) {
                name.extend(char::from_u32(0x10000 + ((hi - 0xD800) << 10) + (cp - 0xDC00)));
                continue;
            }
        }
        if (0xD800..=0xDBFF).contains(&cp) {
            pending = Some(cp);
        } else {
            name.extend(char::from_u32(cp));
        }
    }
    (name, at)
}

fn hex(c: &[char]) -> Option<u32> {
    // Leading zeros are allowed in `\u{…}`, as many as are written.
    let c = match c.iter().position(|&d| d != '0') {
        Some(first) if c.len() - first > 8 => return None,
        Some(first) => &c[first..],
        None if c.is_empty() => return None,
        None => return Some(0),
    };
    c.iter().try_fold(0u32, |v, d| Some(v * 16 + d.to_digit(16)?))
}

/// One piece of a class: a code point, a set of them, or strings (only a class of a `v` pattern has those).
enum Item {
    Char(u32),
    Set(Set),
    Strings,
}

/// What is known of an atom when a quantifier may follow it.
#[derive(Clone, Copy)]
struct Atom {
    /// It can match the empty text.
    nullable: bool,
    /// It is a group with capturing groups inside it.
    captures_inside: bool,
}

const CHAR: Atom = Atom {
    nullable: false,
    captures_inside: false,
};
const ASSERTION: Atom = Atom {
    nullable: true,
    captures_inside: false,
};

/// An open group.
struct Frame {
    /// The modifiers it restores when it closes.
    saved: (bool, bool, bool),
    /// The capturing groups opened before it.
    seen: usize,
    capturing: bool,
    /// Whether an alternative before the current one can match the empty text.
    nullable: bool,
    /// The enclosing alternative's `alt_nullable`.
    outer: bool,
}

struct Tr {
    c: Vec<char>,
    i: usize,
    unicode: bool,
    sets: bool,
    ic: bool,
    ml: bool,
    dot: bool,
    frames: Vec<Frame>,
    /// Whether the current alternative so far can match the empty text.
    alt_nullable: bool,
    groups: usize,
    /// Capturing groups opened so far.
    seen: usize,
    names: GroupNames,
    out: String,
    backtracks: bool,
    approximate: bool,
    /// Spans of the source to spell differently for the ECMAScript engine.
    respelled: Vec<(usize, usize, String)>,
    /// The longest translation wanted; past it, translating stops.
    max_out: usize,
}

impl Tr {
    fn peek(&self, k: usize) -> Option<char> {
        self.c.get(self.i + k).copied()
    }

    fn run(&mut self) {
        while let Some(c) = self.peek(0) {
            if self.out.len() > self.max_out {
                return;
            }
            match c {
                '\\' => {
                    self.i += 1;
                    let atom = self.atom_escape();
                    self.after(atom);
                }
                '[' => {
                    self.i += 1;
                    let (set, negated, strings) = self.class();
                    if strings {
                        self.backtracks = true;
                    }
                    self.emit_class(set, negated);
                    self.after(CHAR);
                }
                '(' => self.open(),
                ')' => {
                    self.i += 1;
                    self.out.push(')');
                    let Some(f) = self.frames.pop() else { continue };
                    (self.ic, self.ml, self.dot) = f.saved;
                    let atom = Atom {
                        nullable: f.nullable || self.alt_nullable,
                        captures_inside: self.seen > f.seen + usize::from(f.capturing),
                    };
                    self.alt_nullable = f.outer;
                    self.after(atom);
                }
                '|' => {
                    self.i += 1;
                    self.out.push('|');
                    if let Some(f) = self.frames.last_mut() {
                        f.nullable |= self.alt_nullable;
                    }
                    self.alt_nullable = true;
                }
                '.' => {
                    self.i += 1;
                    if self.dot {
                        self.out.push_str("(?s:.)");
                    } else {
                        let set = negate(&line_terminators());
                        self.emit_set(&set, false);
                    }
                    self.after(CHAR);
                }
                '^' | '$' => {
                    self.i += 1;
                    if self.ml {
                        // JavaScript's lines also end at `\r`, U+2028 and U+2029, and `^` matches between `\r` and
                        // `\n`; Rust's CRLF mode is the nearest.
                        self.approximate = true;
                        self.out.push_str(if c == '^' { "(?mR:^)" } else { "(?mR:$)" });
                    } else {
                        self.out.push(c);
                    }
                    self.after(ASSERTION);
                }
                '*' | '+' | '?' => {
                    self.i += 1;
                    self.out.push(c);
                }
                _ => {
                    // A `{` that starts no quantifier (without `u`) is itself, like `}` and `]`.
                    self.i += 1;
                    self.literal(c as u32);
                    self.after(CHAR);
                }
            }
        }
    }

    /// After an atom: its quantifier, if one follows. Where JavaScript and Rust repeat differently, the
    /// translation is marked as approximate: JavaScript clears the groups inside a repeated group at each
    /// iteration and stops an iteration that matches nothing, which Rust's engine does not.
    fn after(&mut self, atom: Atom) {
        let (min, max, end) = match self.peek(0) {
            Some('*') => (0, u64::MAX, self.i + 1),
            Some('+') => (1, u64::MAX, self.i + 1),
            Some('?') => (0, 1, self.i + 1),
            Some('{') => match self.quantifier() {
                Some(end) => {
                    let body: String = self.c[self.i + 1..end - 1].iter().collect();
                    let n = |t: &str| t.parse::<u64>().unwrap_or(u64::MAX);
                    match body.split_once(',') {
                        None => (n(&body), n(&body), end),
                        Some((lo, "")) => (n(lo), u64::MAX, end),
                        Some((lo, hi)) => (n(lo), n(hi), end),
                    }
                }
                None => {
                    self.alt_nullable &= atom.nullable;
                    return;
                }
            },
            _ => {
                self.alt_nullable &= atom.nullable;
                return;
            }
        };
        self.out.extend(&self.c[self.i..end]);
        self.i = end;
        if self.peek(0) == Some('?') {
            self.i += 1;
            self.out.push('?');
        }
        if (min, max) != (1, 1) && (atom.nullable || (atom.captures_inside && max > 1)) {
            self.approximate = true;
        }
        self.alt_nullable &= atom.nullable || min == 0;
    }

    /// Where a `{n}`, `{n,}` or `{n,m}` at the cursor ends.
    fn quantifier(&self) -> Option<usize> {
        let mut j = self.i + 1;
        let digits = |j: &mut usize| {
            let s = *j;
            while self.c.get(*j).is_some_and(char::is_ascii_digit) {
                *j += 1;
            }
            *j > s
        };
        if !digits(&mut j) {
            return None;
        }
        if self.c.get(j) == Some(&',') {
            j += 1;
            digits(&mut j);
        }
        (self.c.get(j) == Some(&'}')).then_some(j + 1)
    }

    fn open(&mut self) {
        let capturing =
            self.peek(1) != Some('?') || (self.peek(2) == Some('<') && !matches!(self.peek(3), Some('=' | '!')));
        self.frames.push(Frame {
            saved: (self.ic, self.ml, self.dot),
            seen: self.seen,
            capturing,
            nullable: false,
            outer: self.alt_nullable,
        });
        self.alt_nullable = true;
        if capturing {
            self.seen += 1;
        }
        if self.peek(1) != Some('?') {
            self.i += 1;
            self.out.push('(');
            return;
        }
        match (self.peek(2), self.peek(3)) {
            (Some(':'), _) => {
                self.i += 3;
                self.out.push_str("(?:");
            }
            (Some('=' | '!'), _) | (Some('<'), Some('=' | '!')) => {
                self.backtracks = true;
                self.i += if self.peek(2) == Some('<') { 4 } else { 3 };
                self.out.push_str("(?:");
            }
            (Some('<'), _) => {
                let (_, end) = group_name(&self.c, self.i + 3);
                self.i = end + 1;
                self.out.push('(');
            }
            _ => {
                // Modifiers: `(?ims-ims:`.
                self.i += 2;
                let mut on = true;
                let was_ic = self.ic;
                while let Some(f) = self.peek(0) {
                    self.i += 1;
                    match f {
                        '-' => on = false,
                        'i' => self.ic = on,
                        'm' => self.ml = on,
                        's' => self.dot = on,
                        _ => break,
                    }
                }
                self.out.push_str(match (self.unicode, was_ic, self.ic) {
                    (true, false, true) => "(?i:",
                    (true, true, false) => "(?-i:",
                    _ => "(?:",
                });
            }
        }
    }

    /// A literal code point, folded as the pattern's case-insensitivity has it.
    fn literal(&mut self, cp: u32) {
        if self.ic && !self.unicode {
            let set = fold_legacy(vec![(cp, cp)]);
            if set.len() > 1 || set[0].0 != set[0].1 {
                return self.emit_set(&set, false);
            }
        }
        match char::from_u32(cp) {
            Some(ch) => push_char(&mut self.out, ch),
            // A lone surrogate: the text, being UTF-8, has none.
            None => self.out.push_str(NOTHING),
        }
    }

    fn emit_class(&mut self, set: Set, negated: bool) {
        let set = if self.ic && !self.unicode {
            fold_legacy(set)
        } else {
            set
        };
        self.emit_set(&set, negated);
    }

    fn emit_set(&mut self, set: &Set, negated: bool) {
        // A set that holds most characters is written as the few it does not hold. Not where Rust folds case
        // itself (`u` or `v` with `i`): there `[^…]` is the complement of the folded set, not the folded complement.
        let complement;
        let folded_by_rust = self.ic && self.unicode;
        let (set, negated) = if !folded_by_rust && set.len() > 1 && negate(set).len() < set.len() {
            complement = negate(set);
            (&complement, !negated)
        } else {
            (set, negated)
        };
        let mut body = String::new();
        for &(a, b) in set {
            // Surrogates are not characters of UTF-8 text.
            let a = if (0xD800..=0xDFFF).contains(&a) { 0xE000 } else { a };
            let b = if (0xD800..=0xDFFF).contains(&b) { 0xD7FF } else { b };
            if a > b {
                continue;
            }
            push_class_char(&mut body, a);
            if b > a {
                body.push('-');
                push_class_char(&mut body, b);
            }
        }
        match (body.is_empty(), negated) {
            (true, false) => self.out.push_str(NOTHING),
            (true, true) => self.out.push_str("(?s:.)"),
            (false, _) => {
                self.out.push('[');
                if negated {
                    self.out.push('^');
                }
                self.out.push_str(&body);
                self.out.push(']');
            }
        }
    }

    /// After `\` outside a class.
    fn atom_escape(&mut self) -> Atom {
        let Some(c) = self.peek(0) else { return CHAR };
        match c {
            'b' | 'B' => {
                self.i += 1;
                // With `u` (or `v`) and `i`, U+017F and U+212A are word characters too.
                if self.unicode && self.ic {
                    self.approximate = true;
                }
                self.out.push_str(if c == 'b' { "(?-u:\\b)" } else { "(?-u:\\B)" });
                ASSERTION
            }
            '1'..='9' => {
                let start = self.i;
                let mut n = 0usize;
                while let Some(d) = self.peek(0).and_then(|d| d.to_digit(10)) {
                    n = n.saturating_mul(10).saturating_add(d as usize);
                    self.i += 1;
                }
                if n <= self.groups {
                    self.backtracks = true;
                    self.out.push_str("(?:)");
                    ASSERTION
                } else {
                    self.i = start;
                    let cp = self.legacy_octal();
                    self.literal(cp);
                    CHAR
                }
            }
            'k' if self.unicode || !self.names.is_empty() => {
                self.backtracks = true;
                let (name, end) = group_name(&self.c, self.i + 2);
                if let Some((_, groups)) = self
                    .names
                    .iter()
                    .find(|(n, _)| **n == *name)
                    .filter(|(_, g)| g.len() > 1)
                {
                    let refs: String = groups.iter().map(|g| format!("\\{g}")).collect();
                    self.respelled.push((self.i - 1, end + 1, format!("(?:{refs})")));
                }
                self.i = end + 1;
                self.out.push_str("(?:)");
                ASSERTION
            }
            _ => match self.class_escape(false) {
                Item::Char(cp) => {
                    self.literal(cp);
                    CHAR
                }
                Item::Set(s) => {
                    self.emit_class(s, false);
                    CHAR
                }
                Item::Strings => {
                    self.backtracks = true;
                    self.out.push_str("(?:)");
                    ASSERTION
                }
            },
        }
    }

    /// `\0`–`\377` as Annex B reads a decimal escape that is not a back-reference; `\8` and `\9` are themselves.
    fn legacy_octal(&mut self) -> u32 {
        let first = self.peek(0).unwrap_or('0');
        self.i += 1;
        if !('0'..='7').contains(&first) {
            return first as u32;
        }
        let mut v = first.to_digit(8).unwrap_or(0);
        let mut taken = 1;
        while let Some(d) = self.peek(0).and_then(|d| d.to_digit(8)) {
            if taken == 3 || v * 8 + d > 0o377 {
                break;
            }
            v = v * 8 + d;
            taken += 1;
            self.i += 1;
        }
        v
    }

    /// The escape after `\` (already read) that means a character or a set: in a class or outside one.
    fn class_escape(&mut self, in_class: bool) -> Item {
        let Some(c) = self.peek(0) else {
            return Item::Char('\\' as u32);
        };
        self.i += 1;
        match c {
            'd' => Item::Set(digits()),
            'D' => Item::Set(negate(&digits())),
            'w' => Item::Set(self.word()),
            'W' => Item::Set(negate(&self.word())),
            's' => Item::Set(spaces()),
            'S' => Item::Set(negate(&spaces())),
            'p' | 'P' if self.unicode => {
                let end = self.c[self.i..]
                    .iter()
                    .position(|&x| x == '}')
                    .map_or(self.c.len(), |p| p + self.i);
                let body: String = self.c[(self.i + 1).min(end)..end].iter().collect();
                self.i = end + 1;
                match property(&body) {
                    Some(set) if c == 'P' => Item::Set(negate(&set)),
                    Some(set) => Item::Set((*set).clone()),
                    None => Item::Strings,
                }
            }
            'q' if self.sets && in_class => {
                // `\q{a|bc}`: one-character strings are characters; a longer one makes a class of strings.
                let end = self.c[self.i..]
                    .iter()
                    .position(|&x| x == '}')
                    .map_or(self.c.len(), |p| p + self.i);
                let body = self.c[self.i + 1..end].to_vec();
                self.i = end + 1;
                let mut set = Vec::new();
                for alt in body.split(|&x| x == '|') {
                    let mut sub = Tr {
                        c: alt.to_vec(),
                        i: 0,
                        ..self.child()
                    };
                    let mut cps = Vec::new();
                    while sub.i < sub.c.len() {
                        if sub.c[sub.i] == '\\' {
                            sub.i += 1;
                            match sub.class_escape(true) {
                                Item::Char(cp) => cps.push(cp),
                                _ => return Item::Strings,
                            }
                        } else {
                            cps.push(sub.c[sub.i] as u32);
                            sub.i += 1;
                        }
                    }
                    if cps.len() != 1 {
                        return Item::Strings;
                    }
                    set.push((cps[0], cps[0]));
                }
                Item::Set(normalize(set))
            }
            'b' if in_class => Item::Char(8),
            '-' if in_class => Item::Char('-' as u32),
            't' => Item::Char(9),
            'n' => Item::Char(10),
            'v' => Item::Char(11),
            'f' => Item::Char(12),
            'r' => Item::Char(13),
            '0' if !self.peek(0).is_some_and(|d| d.is_ascii_digit()) => Item::Char(0),
            '0'..='9' if !self.unicode => {
                self.i -= 1;
                Item::Char(self.legacy_octal())
            }
            'c' => match self.peek(0) {
                Some(l)
                    if l.is_ascii_alphabetic() || (in_class && !self.unicode && (l.is_ascii_digit() || l == '_')) =>
                {
                    self.i += 1;
                    Item::Char(l as u32 % 32)
                }
                // Annex B: a `\` that is not an escape is itself, and the `c` is read next.
                _ => {
                    self.i -= 1;
                    Item::Char('\\' as u32)
                }
            },
            'x' => match self.c.get(self.i..self.i + 2).and_then(hex) {
                Some(v) => {
                    self.i += 2;
                    Item::Char(v)
                }
                None => Item::Char('x' as u32),
            },
            'u' => self.unicode_escape(),
            other => Item::Char(other as u32),
        }
    }

    /// After `\u`: `\u{…}` (with `u`/`v`), `\uXXXX`, a surrogate pair of two such escapes, or (without `u`) `u`.
    fn unicode_escape(&mut self) -> Item {
        if self.unicode && self.peek(0) == Some('{') {
            let end = self.c[self.i..]
                .iter()
                .position(|&x| x == '}')
                .map_or(self.c.len(), |p| p + self.i);
            let v = hex(&self.c[self.i + 1..end]).unwrap_or(0xFFFD);
            self.i = end + 1;
            return Item::Char(v);
        }
        let Some(v) = self.c.get(self.i..self.i + 4).and_then(hex) else {
            return Item::Char('u' as u32);
        };
        self.i += 4;
        if (0xD800..=0xDBFF).contains(&v) && self.peek(0) == Some('\\') && self.peek(1) == Some('u') {
            if let Some(lo) = self.c.get(self.i + 2..self.i + 6).and_then(hex) {
                if (0xDC00..=0xDFFF).contains(&lo) {
                    self.i += 6;
                    return Item::Char(0x10000 + ((v - 0xD800) << 10) + (lo - 0xDC00));
                }
            }
        }
        Item::Char(v)
    }

    fn child(&self) -> Tr {
        Tr {
            c: Vec::new(),
            i: 0,
            unicode: self.unicode,
            sets: self.sets,
            ic: self.ic,
            ml: self.ml,
            dot: self.dot,
            frames: Vec::new(),
            alt_nullable: true,
            groups: self.groups,
            seen: 0,
            names: Vec::new(),
            out: String::new(),
            backtracks: false,
            approximate: false,
            respelled: Vec::new(),
            max_out: usize::MAX,
        }
    }

    /// `\w`: ASCII word characters; with `u` or `v` and `i`, also the two characters that fold into them
    /// (U+017F and U+212A), as JavaScript's `WordCharacters` has it.
    fn word(&self) -> Set {
        let mut s = vec![(0x30, 0x39), (0x41, 0x5A), (0x5F, 0x5F), (0x61, 0x7A)];
        if self.unicode && self.ic {
            s.push((0x17F, 0x17F));
            s.push((0x212A, 0x212A));
        }
        normalize(s)
    }

    /// A class after its `[`: its code points, whether it is negated, and whether it holds strings.
    fn class(&mut self) -> (Set, bool, bool) {
        let negated = self.peek(0) == Some('^');
        if negated {
            self.i += 1;
        }
        if self.sets {
            let (set, strings) = self.class_set();
            return (set, negated, strings);
        }
        let mut set: Set = Vec::new();
        while let Some(c) = self.peek(0) {
            if c == ']' {
                self.i += 1;
                break;
            }
            let a = self.class_atom();
            if self.peek(0) == Some('-') && self.peek(1).is_some_and(|n| n != ']') {
                self.i += 1;
                let b = self.class_atom();
                match (a, b) {
                    (Item::Char(x), Item::Char(y)) => set.push((x, y)),
                    // Annex B: a range with a set at either end is both ends and a `-`.
                    (a, b) => {
                        for it in [a, Item::Char('-' as u32), b] {
                            add(&mut set, it);
                        }
                    }
                }
            } else {
                add(&mut set, a);
            }
        }
        (normalize(set), negated, false)
    }

    fn class_atom(&mut self) -> Item {
        let c = self.peek(0).unwrap_or(']');
        self.i += 1;
        if c == '\\' {
            return self.class_escape(true);
        }
        Item::Char(c as u32)
    }

    /// The body of a `v` class after its `[` (and `^`), through its `]`: a union, or a chain of `&&` or `--`.
    fn class_set(&mut self) -> (Set, bool) {
        let mut acc: Set = Vec::new();
        let mut strings = false;
        let mut op: Option<char> = None;
        let mut first = true;
        while let Some(c) = self.peek(0) {
            if c == ']' {
                self.i += 1;
                break;
            }
            if (c == '&' || c == '-') && self.peek(1) == Some(c) {
                self.i += 2;
                op = Some(c);
                continue;
            }
            let (operand, s) = self.class_set_operand();
            strings |= s;
            let operand = if !s && self.peek(0) == Some('-') && self.peek(1) != Some('-') {
                // A range `a-b`.
                self.i += 1;
                let (hi, _) = self.class_set_operand();
                match (operand.first(), hi.first()) {
                    (Some(&(a, _)), Some(&(b, _))) => vec![(a, b)],
                    _ => operand,
                }
            } else {
                operand
            };
            acc = match op {
                _ if first => operand,
                Some('&') => intersect(&acc, &operand),
                Some('-') => subtract(&acc, &operand),
                _ => normalize([acc, operand].concat()),
            };
            first = false;
        }
        (normalize(acc), strings)
    }

    fn class_set_operand(&mut self) -> (Set, bool) {
        let c = self.peek(0).unwrap_or(']');
        self.i += 1;
        match c {
            '[' => {
                let negated = self.peek(0) == Some('^');
                if negated {
                    self.i += 1;
                }
                let (set, s) = self.class_set();
                (if negated { negate(&set) } else { set }, s)
            }
            '\\' => match self.class_escape(true) {
                Item::Char(cp) => (vec![(cp, cp)], false),
                Item::Set(s) => (s, false),
                Item::Strings => (Vec::new(), true),
            },
            _ => (vec![(c as u32, c as u32)], false),
        }
    }
}

/// A class that matches nothing.
const NOTHING: &str = "[^\\x{0}-\\x{10FFFF}]";

fn push_char(out: &mut String, ch: char) {
    // Only Rust's own syntax characters are escaped: an escaped `<` or `>` is a word boundary there.
    if "\\.+*?()|[]{}^$#&-~".contains(ch) {
        out.push('\\');
        out.push(ch);
    } else if ch == ' ' || !(ch.is_control() || ch.is_whitespace()) {
        out.push(ch);
    } else {
        out.push_str(&format!("\\x{{{:X}}}", ch as u32));
    }
}

fn push_class_char(out: &mut String, cp: u32) {
    match char::from_u32(cp) {
        // Letters and other visible characters as themselves: shorter than an escape, and nothing in a class.
        Some(ch) if ch.is_ascii_alphanumeric() || (!ch.is_ascii() && !ch.is_control() && !ch.is_whitespace()) => {
            out.push(ch)
        }
        _ => out.push_str(&format!("\\x{{{cp:X}}}")),
    }
}

fn add(set: &mut Set, it: Item) {
    match it {
        Item::Char(c) => set.push((c, c)),
        Item::Set(s) => set.extend(s),
        Item::Strings => {}
    }
}

pub fn normalize(mut s: Set) -> Set {
    s.sort_unstable();
    let mut out: Set = Vec::with_capacity(s.len());
    for (a, b) in s {
        if a > b {
            continue;
        }
        match out.last_mut() {
            Some(last) if a <= last.1.saturating_add(1) => last.1 = last.1.max(b),
            _ => out.push((a, b)),
        }
    }
    out
}

pub fn negate(s: &Set) -> Set {
    let mut out = Vec::new();
    let mut next = 0u32;
    for &(a, b) in s {
        if a > next {
            out.push((next, a - 1));
        }
        next = b + 1;
    }
    if next <= MAX {
        out.push((next, MAX));
    }
    out
}

fn intersect(a: &Set, b: &Set) -> Set {
    // Both are sorted and disjoint: one pass over the two.
    let mut out = Vec::new();
    let (mut i, mut j) = (0, 0);
    while i < a.len() && j < b.len() {
        let (lo, hi) = (a[i].0.max(b[j].0), a[i].1.min(b[j].1));
        if lo <= hi {
            out.push((lo, hi));
        }
        if a[i].1 < b[j].1 {
            i += 1;
        } else {
            j += 1;
        }
    }
    out
}

fn subtract(a: &Set, b: &Set) -> Set {
    intersect(a, &negate(b))
}

fn digits() -> Set {
    vec![(0x30, 0x39)]
}

/// JavaScript's `\s`: `WhiteSpace` and `LineTerminator`.
fn spaces() -> Set {
    normalize(vec![
        (9, 13),
        (0x20, 0x20),
        (0xA0, 0xA0),
        (0x1680, 0x1680),
        (0x2000, 0x200A),
        (0x2028, 0x2029),
        (0x202F, 0x202F),
        (0x205F, 0x205F),
        (0x3000, 0x3000),
        (0xFEFF, 0xFEFF),
    ])
}

fn line_terminators() -> Set {
    vec![(10, 10), (13, 13), (0x2028, 0x2029)]
}

/// JavaScript's `Canonicalize` without `u`: a character's `toUpperCase`, unless that is longer than one character
/// or would turn a non-ASCII character into an ASCII one.
fn canonical(cp: u32) -> u32 {
    let Some(ch) = char::from_u32(cp) else { return cp };
    let mut up = ch.to_uppercase();
    match (up.next(), up.next()) {
        (Some(u), None) if !(cp >= 128 && (u as u32) < 128) => u as u32,
        _ => cp,
    }
}

/// Where every character with a case mapping is: the rest of U+0000–U+1FFFF holds scripts without case (CJK,
/// Hangul, private use, cuneiform, Tangut…), so the table below is built without reading it. A test checks
/// that the whole range gives the same table.
const CASED: &[(u32, u32)] = &[
    (0, 0x33FF),
    (0xA000, 0xABFF),
    (0xFB00, 0x11FFF),
    (0x16A00, 0x16FFF),
    (0x1B000, 0x1FFFF),
];

/// Every character with a canonical form another character shares, as (canonical, character), sorted: the only
/// characters a case-insensitive pattern without `u` adds to a class. Computed once for the process.
fn legacy_folds() -> &'static [(u32, u32)] {
    static FOLDS: OnceLock<Vec<(u32, u32)>> = OnceLock::new();
    FOLDS.get_or_init(|| {
        let mut by: HashMap<u32, Vec<u32>> = HashMap::new();
        for cp in CASED
            .iter()
            .flat_map(|&(a, b)| a..=b)
            .filter(|c| !(0xD800..=0xDFFF).contains(c))
        {
            let k = canonical(cp);
            if k != cp {
                by.entry(k).or_default().push(cp);
            }
        }
        let mut v: Vec<(u32, u32)> = Vec::new();
        for (k, members) in by {
            v.push((k, k));
            v.extend(members.into_iter().map(|m| (k, m)));
        }
        v.sort_unstable();
        v
    })
}

/// A class closed under case-insensitive matching without `u`: every character whose canonical form is that of
/// one in the class.
fn fold_legacy(set: Set) -> Set {
    let ascii = set.iter().all(|&(_, b)| b < 128);
    let mut out = set.clone();
    if ascii {
        // ASCII letters fold only into each other: no other character canonicalizes to an ASCII one.
        for &(a, b) in &set {
            for cp in a..=b {
                let ch = cp as u8;
                if ch.is_ascii_alphabetic() {
                    let o = (ch ^ 0x20) as u32;
                    out.push((o, o));
                }
            }
        }
        return normalize(out);
    }
    let folds = legacy_folds();
    let contains = |cp: u32| {
        set.binary_search_by(|&(a, b)| {
            if b < cp {
                std::cmp::Ordering::Less
            } else if a > cp {
                std::cmp::Ordering::Greater
            } else {
                std::cmp::Ordering::Equal
            }
        })
        .is_ok()
    };
    let mut k = 0;
    while k < folds.len() {
        let canon = folds[k].0;
        let end = folds[k..]
            .iter()
            .position(|&(c, _)| c != canon)
            .map_or(folds.len(), |p| p + k);
        if folds[k..end].iter().any(|&(_, m)| contains(m)) {
            out.extend(folds[k..end].iter().map(|&(_, m)| (m, m)));
        }
        k = end;
    }
    normalize(out)
}

/// The code points of `\p{body}` (a property, or a property and its value, by JavaScript's names), from the
/// ECMAScript engine's own Unicode data. `None` for a property of strings, which is no set of code points.
fn property(body: &str) -> Option<Arc<Set>> {
    // Each property is found once for the process: a few milliseconds, and its pattern is compiled only once.
    static PROPERTIES: OnceLock<Mutex<HashMap<String, Option<Arc<Set>>>>> = OnceLock::new();
    let cache = PROPERTIES.get_or_init(Default::default);
    if let Some(found) = cache.lock().ok().and_then(|c| c.get(body).cloned()) {
        return found;
    }
    let set = property_set(body).map(Arc::new);
    if let Ok(mut c) = cache.lock() {
        c.insert(body.to_string(), set.clone());
    }
    set
}

/// Ranges in which every character has the same value of every property a pattern can name: unassigned planes
/// and private use, each without the two noncharacters that end its plane. A property holds for all of a range or
/// for none of it, so the first character stands for the rest. A test checks this against the Unicode data.
const UNIFORM: &[(u32, u32)] = &[
    (0xE000, 0xF8FF),
    (0x2FA20, 0x2FFFD),
    (0x33480, 0x3FFFD),
    (0x40000, 0x4FFFD),
    (0x50000, 0x5FFFD),
    (0x60000, 0x6FFFD),
    (0x70000, 0x7FFFD),
    (0x80000, 0x8FFFD),
    (0x90000, 0x9FFFD),
    (0xA0000, 0xAFFFD),
    (0xB0000, 0xBFFFD),
    (0xC0000, 0xCFFFD),
    (0xD0000, 0xDFFFD),
    (0xE1000, 0xEFFFD),
    (0xF0000, 0xFFFFD),
    (0x100000, 0x10FFFD),
];

/// Every character in order, with only the first of each `UNIFORM` range.
fn sample_text() -> &'static str {
    static TEXT: OnceLock<String> = OnceLock::new();
    TEXT.get_or_init(|| {
        let mut text = String::new();
        let mut cp = 0;
        while cp <= MAX {
            if let Some(ch) = char::from_u32(cp) {
                text.push(ch);
            }
            cp = match UNIFORM.binary_search_by_key(&cp, |&(a, _)| a) {
                Ok(i) => UNIFORM[i].1 + 1,
                Err(_) => cp + 1,
            };
        }
        text
    })
}

fn property_set(body: &str) -> Option<Set> {
    // The engine finds each run of characters that have the property, in order, so each run is one range; a
    // character that stands for a uniform range ends its run at the end of that range.
    let re = regress::Regex::with_flags(&format!("\\p{{{body}}}+"), "u").ok()?;
    let text = sample_text();
    let mut set = Vec::new();
    for m in re.find_iter(text) {
        let run = &text[m.start()..m.end()];
        let first = run.chars().next()? as u32;
        let last = run.chars().next_back()? as u32;
        let last = match UNIFORM.binary_search_by_key(&last, |&(a, _)| a) {
            Ok(i) => UNIFORM[i].1,
            Err(_) => last,
        };
        set.push((first, last));
    }
    Some(normalize(set))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rust(src: &str, flags: &str) -> String {
        validate(src, flags).unwrap();
        translate(src, flags, None).unwrap().rust
    }

    #[test]
    fn classes_mean_what_they_mean_in_javascript() {
        assert_eq!(rust("a.b", ""), "a[^\\x{A}\\x{D}\\x{2028}-\\x{2029}]b");
        // Annex B: a `{` that starts no quantifier is itself (Chakra's `/({([^}]*)})/g`).
        assert_eq!(rust("({([^}]*)})", "g"), "(\\{([^\\x{7D}]*)\\})");
        regex::Regex::new(&rust("({([^}]*)})", "g")).unwrap();
        assert_eq!(rust("\\d+", ""), "[0-9]+");
        assert_eq!(rust("[\\d-a]", ""), "[\\x{2D}0-9a]");
        assert_eq!(rust("a{", ""), "a\\{");
        assert_eq!(rust("\\cJ", ""), "\\x{A}");
        assert_eq!(rust("\\8", ""), "8");
        assert_eq!(rust("k", "i"), "[Kk]");
        assert!(translate("(a)\\1", "", None).unwrap().backtracks);
        assert!(translate("^a$", "m", None).unwrap().approximate);
    }

    #[test]
    fn properties_come_from_unicode_data() {
        let greek = property("Script=Greek").unwrap();
        assert!(greek.iter().any(|&(a, b)| a <= 0x3B1 && 0x3B1 <= b));
        assert!(property("RGI_Emoji").is_none());
        assert!(validate("\\p{ascii}", "u").is_err());
    }

    #[test]
    fn javascript_and_rust_repeat_differently_only_where_marked() {
        // An escaped `<` is a word boundary in Rust: JavaScript's `\<` and `<` are the character.
        assert_eq!(rust("(?<lt><)\\<", ""), "(<)<");
        assert!(!translate("(\\d{3})+", "", None).unwrap().approximate);
        // Groups inside a repeated group, and a repeated group that can match nothing.
        assert!(translate("((a+)?(b+)?)*", "", None).unwrap().approximate);
        assert!(translate("(a?b??)*", "", None).unwrap().approximate);
        assert!(!translate("(?:ab)*c", "", None).unwrap().approximate);
        // A back-reference to a name two groups share refers to both.
        let t = translate("(?:(?<x>a)|(?<x>b))\\k<x>", "", None).unwrap();
        assert_eq!(t.backtracking_source.as_deref(), Some("(?:(?<x>a)|(?<x>b))(?:\\1\\2)"));
    }

    #[test]
    fn a_translation_stops_at_its_bound() {
        let src = "\\p{L}".repeat(2000);
        validate(&src, "u").unwrap();
        let started = std::time::Instant::now();
        assert!(translate(&src, "u", Some(1 << 20)).is_err());
        assert!(started.elapsed() < std::time::Duration::from_secs(2));
        // A set that holds most characters is written as the few it does not hold.
        let not_letters = rust("\\P{L}", "u");
        assert!(not_letters.starts_with("[^") && not_letters.len() < rust("\\p{L}", "u").len() + 2);
    }

    #[test]
    fn no_character_past_the_second_plane_has_a_case() {
        for cp in (0x20000..=MAX).filter_map(char::from_u32) {
            assert!(cp.to_uppercase().eq([cp]) && cp.to_lowercase().eq([cp]), "{cp:?}");
        }
    }

    #[test]
    fn case_without_unicode_folds_by_upper_case() {
        // U+017F (long s) upper-cases to an ASCII `S`, so without `u` it is not folded into `s`.
        let s = fold_legacy(vec![(0x73, 0x73)]);
        assert_eq!(s, vec![(0x53, 0x53), (0x73, 0x73)]);
        let sigma = fold_legacy(vec![(0x3C3, 0x3C3)]);
        let has = |cp: u32| sigma.iter().any(|&(a, b)| a <= cp && cp <= b);
        assert!(has(0x3A3) && has(0x3C2) && has(0x3C3));
    }

    #[test]
    fn uniform_ranges_hold_one_value_of_every_property() {
        // ECMAScript's binary properties, but `Any` and `Assigned`, which only the general category decides.
        const BINARY: &[&str] = &[
            "ASCII",
            "ASCII_Hex_Digit",
            "Alphabetic",
            "Bidi_Control",
            "Bidi_Mirrored",
            "Case_Ignorable",
            "Cased",
            "Changes_When_Casefolded",
            "Changes_When_Casemapped",
            "Changes_When_Lowercased",
            "Changes_When_NFKC_Casefolded",
            "Changes_When_Titlecased",
            "Changes_When_Uppercased",
            "Dash",
            "Default_Ignorable_Code_Point",
            "Deprecated",
            "Diacritic",
            "Emoji",
            "Emoji_Component",
            "Emoji_Modifier",
            "Emoji_Modifier_Base",
            "Emoji_Presentation",
            "Extended_Pictographic",
            "Extender",
            "Grapheme_Base",
            "Grapheme_Extend",
            "Hex_Digit",
            "IDS_Binary_Operator",
            "IDS_Trinary_Operator",
            "ID_Continue",
            "ID_Start",
            "Ideographic",
            "Join_Control",
            "Logical_Order_Exception",
            "Lowercase",
            "Math",
            "Noncharacter_Code_Point",
            "Pattern_Syntax",
            "Pattern_White_Space",
            "Quotation_Mark",
            "Radical",
            "Regional_Indicator",
            "Sentence_Terminal",
            "Soft_Dotted",
            "Terminal_Punctuation",
            "Unified_Ideograph",
            "Uppercase",
            "Variation_Selector",
            "White_Space",
            "XID_Continue",
            "XID_Start",
        ];
        let any_binary = regress::Regex::with_flags(
            &format!("[{}]", BINARY.iter().map(|p| format!("\\p{{{p}}}")).collect::<String>()),
            "u",
        )
        .unwrap();
        let all = |pattern: &str, text: &str| {
            let re = regress::Regex::with_flags(&format!("^{pattern}*$"), "u").unwrap();
            re.find(text).is_some()
        };
        for &(a, b) in UNIFORM {
            let text: String = (a..=b).filter_map(char::from_u32).collect();
            let category = if all("\\p{gc=Cn}", &text) { "Cn" } else { "Co" };
            assert!(
                all(&format!("\\p{{gc={category}}}"), &text),
                "{a:X}-{b:X}: one general category"
            );
            assert!(
                all("\\p{sc=Zzzz}", &text) && all("\\p{scx=Zzzz}", &text),
                "{a:X}-{b:X}: no script"
            );
            assert!(any_binary.find(&text).is_none(), "{a:X}-{b:X}: a binary property");
        }
        // And the shortcut finds what reading every character finds.
        for body in [
            "L",
            "Cn",
            "Any",
            "Assigned",
            "Co",
            "sc=Han",
            "Noncharacter_Code_Point",
            "C",
        ] {
            let re = regress::Regex::with_flags(&format!("\\p{{{body}}}+"), "u").unwrap();
            let all: String = (0..=MAX).filter_map(char::from_u32).collect();
            let mut slow = Vec::new();
            for m in re.find_iter(&all) {
                let run = &all[m.start()..m.end()];
                slow.push((
                    run.chars().next().unwrap() as u32,
                    run.chars().next_back().unwrap() as u32,
                ));
            }
            assert_eq!(property_set(body).unwrap(), normalize(slow), "\\p{{{body}}}");
        }
    }

    #[test]
    fn case_mappings_are_all_in_the_cased_ranges() {
        for cp in (0..0x110000u32).filter(|c| !CASED.iter().any(|&(a, b)| (a..=b).contains(c))) {
            assert_eq!(canonical(cp), cp, "U+{cp:04X}");
            if let Some(ch) = char::from_u32(cp) {
                assert!(ch.to_lowercase().eq([ch]), "U+{cp:04X}");
            }
        }
    }
}
