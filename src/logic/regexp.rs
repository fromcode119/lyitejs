//! A JavaScript regular expression behind one interface, run by one of two engines.
//!
//! A pattern the linear-time engine can run runs there, so no pattern — one built from data included — can take
//! exponential time. What only a backtracking engine can do (lookahead, lookbehind, back-references) runs on an
//! ECMAScript engine with JavaScript's own semantics; such patterns are written in an application's code.

use crate::logic::jstr::Str;
use std::cell::{Cell, OnceCell, RefCell};
use std::rc::{Rc, Weak};

use super::interp::{Interp, R};
use super::regexp_syntax;
use super::value::{Kind, LastIndex, Slot, O, V};

pub enum Engine {
    Linear(Linear),
    /// A pattern that ends with the lookahead `(?=\/|$)`, rewritten as `(\/)|$` so it runs on the linear engine: the
    /// extra last group holds the slash the lookahead would only have looked at, and the match ends before it.
    Slash(Linear),
    Full(regress::Regex),
}

/// A pattern on the linear-time engine, built as `regex::Regex` builds one (the same configuration and the same
/// searches), so that whether it searches with a prefilter can be chosen per pattern.
pub struct Linear(regex_automata::meta::Regex);

/// How large a compiled pattern may be before it is built a second time without a prefilter, to see whether the
/// prefilter is what makes it large. The largest patterns programs write in practice are alternations of many
/// names (100-120 KB, nearly all of it the pattern's own automata); one whose prefilter is large is above this.
const LARGE_PATTERN: usize = 128 << 10;

/// The most memory a pattern's prefilter may take. A prefilter finds where a match may start by the literals the
/// pattern begins with: for most patterns it takes a few bytes to a few kilobytes and saves real time. A
/// case-insensitive alternation of many words begins with every casing of every word, and the automaton that finds
/// those hundreds of literals at once can take hundreds of kilobytes (190 KB for an alternation of 30 file
/// extensions), held for the life of the process. Such a pattern searches without one: its own lazy DFA reads the
/// text instead, and a pattern anchored at the end (`\.(pdf|zip|...)$`) is searched backwards from there anyway.
const PREFILTER_BUDGET: usize = 64 << 10;

impl Linear {
    /// Fails with the reason the pattern does not compile here (too large, or not valid for the engine).
    fn build(pattern: &str, limit: usize) -> Result<Linear, String> {
        use regex_automata::{meta, util::syntax, MatchKind};
        let build = |prefilter: bool| {
            meta::Builder::new()
                .configure(
                    meta::Config::new()
                        .nfa_size_limit(Some(limit))
                        .hybrid_cache_capacity(limit)
                        .match_kind(MatchKind::LeftmostFirst)
                        .utf8_empty(true)
                        .auto_prefilter(prefilter),
                )
                .syntax(syntax::Config::new().utf8(true))
                .build(pattern)
                .map_err(|e| e.to_string())
        };
        let with = build(true)?;
        if with.memory_usage() > LARGE_PATTERN {
            if let Ok(without) = build(false) {
                if without.memory_usage() + PREFILTER_BUDGET < with.memory_usage() {
                    return Ok(Linear(without));
                }
            }
        }
        Ok(Linear(with))
    }

    fn captures_len(&self) -> usize {
        self.0.group_info().group_len(regex_automata::PatternID::ZERO)
    }

    fn find_at(&self, hay: &str, start: usize) -> Option<(usize, usize)> {
        let input = regex_automata::Input::new(hay).span(start..hay.len());
        self.0.search(&input).map(|m| (m.start(), m.end()))
    }

    fn captures_at(&self, hay: &str, start: usize) -> Option<Spans> {
        let input = regex_automata::Input::new(hay).span(start..hay.len());
        let mut caps = self.0.create_captures();
        self.0.search_captures(&input, &mut caps);
        caps.is_match().then(|| {
            (0..self.captures_len())
                .map(|i| caps.get_group(i).map(|g| (g.start, g.end)))
                .collect()
        })
    }

    fn is_match_at(&self, hay: &str, start: usize) -> bool {
        let input = regex_automata::Input::new(hay).earliest(true).span(start..hay.len());
        self.0.search_half(&input).is_some()
    }
}

/// Named groups, each name once in the order it first appears, with the groups that carry it (two alternatives
/// may each have a group of the same name).
type Names = Rc<[(Str, Vec<usize>)]>;

pub struct Re {
    /// The compiled pattern: always there when the pattern is made, and again from its next search on once it was let
    /// go ([`forget_engines`]).
    engine: OnceCell<Engine>,
    names: Names,
    /// Written in the program's own code, not built from data.
    trusted: bool,
    /// The pattern and its flags, to compile it again from.
    src: Str,
    flags: Str,
    /// Whether the compiled pattern was let go once: compiled again, it stays.
    forgotten: Cell<bool>,
}

thread_local! {
    /// The patterns of this thread whose compiled form [`forget_engines`] may let go of.
    static COMPILED: RefCell<Vec<Weak<Re>>> = const { RefCell::new(Vec::new()) };
}

/// Lets go of the compiled form of every pattern made since this last ran: one searched with again is compiled again,
/// and then stays. A program makes most of its patterns while it loads, and a page uses few of them. Of those that
/// stay, the working memory of their searches goes, made again by the next. Returns how many were let go.
///
/// # Safety
///
/// No search runs on this thread.
pub(super) unsafe fn forget_engines() -> usize {
    let mut went = 0;
    COMPILED.with(|c| {
        c.borrow_mut().retain(|re| {
            let Some(re) = re.upgrade() else { return false };
            // SAFETY: a `OnceCell` is an `UnsafeCell`, so its content may be written through a shared reference, and
            // an engine is only borrowed by a search, of which the caller promises there is none.
            let engine = unsafe { &mut *(&raw const re.engine).cast_mut() };
            if !re.forgotten.replace(true) {
                went += usize::from(engine.take().is_some());
            } else if let Some(Engine::Linear(r) | Engine::Slash(r)) = engine.get_mut() {
                // A clone shares the compiled pattern and starts with no working memory.
                r.0 = r.0.clone();
            }
            true
        });
        c.borrow_mut().shrink_to_fit();
    });
    went
}

/// How large a pattern built from data may be: its source, and its translation and compiled program.
const DATA_SOURCE_LIMIT: usize = 1 << 15;
const DATA_LIMIT: usize = 1 << 20;

/// Why a pattern does not compile.
pub enum Refused {
    /// It is not a valid JavaScript pattern: a `SyntaxError`.
    Syntax(String),
    /// It is valid but cannot run here: built from data and needing the backtracking engine, or too large.
    Unsupported(String),
}

/// One matched span of the text.
#[derive(Clone, Copy)]
pub struct M<'h> {
    hay: &'h str,
    start: usize,
    end: usize,
}

impl<'h> M<'h> {
    pub fn start(&self) -> usize {
        self.start
    }
    pub fn end(&self) -> usize {
        self.end
    }
    pub fn as_str(&self) -> &'h str {
        &self.hay[self.start..self.end]
    }
}

/// The byte spans of a match and its groups; a pattern with a few groups keeps them without allocating.
type Spans = smallvec::SmallVec<[Option<(usize, usize)>; 4]>;

/// A match and its groups, as byte spans of the text.
pub struct Caps<'h> {
    hay: &'h str,
    spans: Spans,
    names: Option<Names>,
}

impl<'h> Caps<'h> {
    fn span(&self, s: Option<(usize, usize)>) -> Option<M<'h>> {
        s.map(|(start, end)| M {
            hay: self.hay,
            start,
            end,
        })
    }
    pub fn get(&self, i: usize) -> Option<M<'h>> {
        self.spans.get(i).copied().flatten().and_then(|s| self.span(Some(s)))
    }
    pub fn len(&self) -> usize {
        self.spans.len()
    }
    pub fn iter(&self) -> impl Iterator<Item = Option<M<'h>>> + '_ {
        self.spans.iter().map(|s| self.span(*s))
    }
    /// The group named `n` that took part in the match, if one did.
    /// Whether the pattern has named groups.
    pub fn has_names(&self) -> bool {
        self.names.is_some()
    }

    pub fn name(&self, n: &str) -> Option<M<'h>> {
        let names = self.names.as_ref()?;
        let (_, groups) = names.iter().find(|(k, _)| &**k == n)?;
        groups.iter().find_map(|&g| self.get(g))
    }
}

/// What a router ends the pattern of a route that matches the start of the path with.
const SLASH_LOOKAHEADS: [&str; 2] = [r"(?:(?=\/|$))", r"(?=\/|$)"];

/// The pattern with its final `(?=\/|$)` rewritten as `(?:(\/)|$)`, which the linear engine runs (a pattern built from
/// data that needs the backtracking engine can take time that grows without bound; this one cannot). The same match
/// is found: both engines take the first alternative that works in the same order, and the lookahead only differs in
/// not consuming the slash, which the last group tells.
fn rewrite_slash_lookahead(src: &str, flags: &str) -> Option<String> {
    if flags.contains('m') {
        return None;
    }
    let prefix = SLASH_LOOKAHEADS.iter().find_map(|end| src.strip_suffix(end))?;
    Some(format!(r"{prefix}(?:(\/)|$)"))
}

impl Re {
    /// A JavaScript pattern with its flags. `trusted`: the pattern is written in the program's own code; only
    /// such a pattern may run on the backtracking engine, so a pattern built from data runs in linear time or is
    /// refused. A pattern the linear engine expresses exactly runs there, whoever wrote it.
    pub fn new(src: &str, flags: &str, trusted: bool) -> Result<Rc<Re>, Refused> {
        let (engine, names) = Re::compile(src, flags, trusted)?;
        let re = Rc::new(Re {
            engine: engine.into(),
            names,
            trusted,
            src: src.into(),
            flags: flags.into(),
            forgotten: Cell::new(false),
        });
        // What is made to be kept (`SEAL_NEW`) is shared with the processes made from this one: it stays.
        if !super::sealed::SEAL_NEW.with(|s| s.get()) {
            COMPILED.with(|c| {
                let mut c = c.borrow_mut();
                // A process that never rests would keep a handle of every pattern it dropped.
                if c.len() == c.capacity() {
                    c.retain(|re| re.strong_count() > 0);
                }
                c.push(Rc::downgrade(&re));
            });
        }
        Ok(re)
    }

    #[inline]
    fn engine(&self) -> &Engine {
        self.engine
            .get_or_init(|| match Re::compile(&self.src, &self.flags, self.trusted) {
                Ok((engine, _)) => engine,
                Err(_) => unreachable!("a pattern that compiled once compiles again"),
            })
    }

    fn compile(src: &str, flags: &str, trusted: bool) -> Result<(Engine, Names), Refused> {
        // Patterns can come from data (`new RegExp(text)`): each is bounded in size, before it is read and as it
        // is translated, as well as when it is compiled.
        let limit = if trusted { 1 << 24 } else { DATA_LIMIT };
        if !trusted && src.len() > DATA_SOURCE_LIMIT {
            return Err(Refused::Unsupported(format!(
                "regular expression built from data longer than {DATA_SOURCE_LIMIT} bytes"
            )));
        }
        regexp_syntax::validate(src, flags).map_err(Refused::Syntax)?;
        let t = regexp_syntax::translate(src, flags, (!trusted).then_some(limit)).map_err(Refused::Unsupported)?;
        let names: Names = t.names.into();
        let full = || -> Result<(Engine, Names), Refused> {
            let source = t.backtracking_source.as_deref().unwrap_or(src);
            let r = regress::Regex::with_flags(source, regexp_syntax::engine_flags(flags).as_str())
                .map_err(|e| Refused::Syntax(format!("Invalid regular expression: /{src}/{flags}: {e}")))?;
            Ok((Engine::Full(r), names.clone()))
        };
        if t.backtracks {
            if trusted {
                return full();
            }
            // A route's matcher ends with a lookahead for a slash or the end: the same match without it runs on
            // the linear engine, whatever the rest of the pattern is.
            if let Some(rewritten) = rewrite_slash_lookahead(src, flags) {
                let linear = regexp_syntax::translate(&rewritten, flags, Some(limit))
                    .ok()
                    .filter(|r| !r.backtracks);
                if let Some(r) = linear {
                    if let Ok(re) = Linear::build(&r.rust, limit) {
                        return Ok((Engine::Slash(re), names));
                    }
                }
            }
            return Err(Refused::Unsupported(format!(
                "regular expression /{src}/{flags} built from data: lookaround, a back-reference or a class of \
                 strings needs the backtracking engine"
            )));
        }
        if t.approximate && trusted {
            return full();
        }
        match Linear::build(&t.rust, limit) {
            Ok(r) => Ok((Engine::Linear(r), names)),
            Err(_) if trusted => full(),
            Err(e) => Err(Refused::Unsupported(format!("regular expression /{src}/{flags}: {e}"))),
        }
    }

    /// Whether the pattern was written in the program's own code.
    pub fn trusted(&self) -> bool {
        self.trusted
    }

    /// The names of named groups, each once, in the order they first appear.
    pub fn capture_names(&self) -> impl Iterator<Item = &str> {
        self.names.iter().map(|(n, _)| &**n)
    }

    fn names(&self) -> Option<Names> {
        (!self.names.is_empty()).then(|| self.names.clone())
    }

    pub fn captures_at<'h>(&self, hay: &'h str, start: usize) -> Option<Caps<'h>> {
        match self.engine() {
            // Without groups, only where the match is is wanted: the DFA finds that without the capturing engine.
            Engine::Linear(r) if r.captures_len() == 1 => r.find_at(hay, start).map(|m| Caps {
                hay,
                spans: smallvec::smallvec![Some(m)],
                names: None,
            }),
            Engine::Linear(r) => r.captures_at(hay, start).map(|spans| Caps {
                hay,
                spans,
                names: self.names(),
            }),
            Engine::Slash(r) => r.captures_at(hay, start).map(|mut spans| {
                // The last group is the slash the lookahead looked at: the match and the groups end before it.
                if let Some(Some((slash, _))) = spans.pop() {
                    if let Some(Some((_, end))) = spans.first_mut() {
                        *end = slash;
                    }
                }
                Caps {
                    hay,
                    spans,
                    names: self.names(),
                }
            }),
            Engine::Full(r) => {
                if start > hay.len() {
                    return None;
                }
                r.find_from(hay, start).next().map(|m| Caps {
                    hay,
                    spans: m.groups().map(|g| g.map(|g| (g.start, g.end))).collect(),
                    names: self.names(),
                })
            }
        }
    }

    pub fn captures<'h>(&self, hay: &'h str) -> Option<Caps<'h>> {
        self.captures_at(hay, 0)
    }

    /// Every match from the start, as a global (`g`) search finds them.
    pub fn captures_iter<'h>(&self, hay: &'h str) -> Vec<Caps<'h>> {
        // JavaScript's loop, for both engines: each search starts where the last match ended, and after an empty
        // match it moves on by one character. (The linear engine's own iterator also skips an empty match right
        // where a longer one ended, which JavaScript reports: `"aaa".replace(/a*/g, "-")` is `"--"`.)
        let mut out = Vec::new();
        let mut at = 0;
        while at <= hay.len() {
            let Some(c) = self.captures_at(hay, at) else { break };
            let (s, e) = c.spans[0].unwrap();
            at = if e > s {
                e
            } else {
                e + hay[e..].chars().next().map_or(1, char::len_utf8)
            };
            out.push(c);
        }
        out
    }

    /// Where the first match at or after `start` is, without its groups: the linear engine finds that with its
    /// DFA alone.
    pub fn find_at<'h>(&self, hay: &'h str, start: usize) -> Option<M<'h>> {
        let (start, end) = match self.engine() {
            Engine::Linear(r) => r.find_at(hay, start)?,
            Engine::Slash(_) => return self.captures_at(hay, start).and_then(|c| c.get(0)),
            Engine::Full(r) => {
                if start > hay.len() {
                    return None;
                }
                r.find_from(hay, start).next().map(|m| (m.start(), m.end()))?
            }
        };
        Some(M { hay, start, end })
    }

    pub fn find<'h>(&self, hay: &'h str) -> Option<M<'h>> {
        self.find_at(hay, 0)
    }

    /// Every match from the start, without groups, as a global (`g`) search finds them (the loop of
    /// `captures_iter`).
    pub fn find_iter<'h>(&self, hay: &'h str) -> Vec<M<'h>> {
        let mut out = Vec::new();
        let mut at = 0;
        while at <= hay.len() {
            let Some(m) = self.find_at(hay, at) else { break };
            at = if m.end > m.start {
                m.end
            } else {
                m.end + hay[m.end..].chars().next().map_or(1, char::len_utf8)
            };
            out.push(m);
        }
        out
    }

    pub fn is_match(&self, hay: &str) -> bool {
        self.is_match_at(hay, 0)
    }

    /// Whether the pattern matches at or after `start`, without finding where.
    pub fn is_match_at(&self, hay: &str, start: usize) -> bool {
        match self.engine() {
            Engine::Linear(r) | Engine::Slash(r) => r.is_match_at(hay, start),
            Engine::Full(r) => start <= hay.len() && r.find_from(hay, start).next().is_some(),
        }
    }
}

/// Where a RegExp String Iterator keeps the expression, the text and its flags.
const ITERATOR_STATE: &str = "@@RegExpStringIterator";

/// The flags in the order `RegExp.prototype.flags` lists them.
pub fn canonical_flags(flags: &str) -> String {
    "dgimsuvy".chars().filter(|c| flags.contains(*c)).collect()
}

/// `EscapeRegExpPattern`: the source as it can be written between two slashes and read back as the same pattern.
pub fn escape_source(src: &str) -> String {
    if src.is_empty() {
        return "(?:)".into();
    }
    let mut out = String::with_capacity(src.len());
    let mut escaped = false;
    let mut in_class = false;
    for c in src.chars() {
        match c {
            '\n' => out.push_str(if escaped { "n" } else { "\\n" }),
            '\r' => out.push_str(if escaped { "r" } else { "\\r" }),
            '\u{2028}' => out.push_str(if escaped { "u2028" } else { "\\u2028" }),
            '\u{2029}' => out.push_str(if escaped { "u2029" } else { "\\u2029" }),
            '/' if !escaped && !in_class => out.push_str("\\/"),
            _ => out.push(c),
        }
        if !escaped {
            match c {
                '[' => in_class = true,
                ']' => in_class = false,
                _ => {}
            }
        }
        escaped = !escaped && c == '\\';
    }
    out
}

/// What `RegExp.prototype`'s accessors answer for a regular expression: its flags and its source.
pub fn member(src: &str, flags: &str, key: &str) -> Option<V> {
    let flag = |c: char| Some(V::Bool(flags.contains(c)));
    match key {
        "source" => Some(V::Str(Str::from(escape_source(src)))),
        "flags" => Some(V::Str(Str::from(canonical_flags(flags)))),
        "global" => flag('g'),
        "ignoreCase" => flag('i'),
        "multiline" => flag('m'),
        "dotAll" => flag('s'),
        "unicode" => flag('u'),
        "unicodeSets" => flag('v'),
        "sticky" => flag('y'),
        "hasIndices" => flag('d'),
        _ => None,
    }
}

/// The UTF-16 index of byte `byte` of `s`.
pub fn utf16_index(s: &str, byte: usize) -> usize {
    // Counted from the bytes without decoding: every byte that starts a character is one unit, and a character of
    // four bytes is two (a surrogate pair). The loop has no branches, so it runs many bytes at a time.
    s.as_bytes()[..byte]
        .iter()
        .map(|&b| usize::from(b & 0xc0 != 0x80) + usize::from(b >= 0xf0))
        .sum()
}

/// The byte of `s` where UTF-16 index `unit` is, or the next character's when it falls inside a surrogate pair.
pub fn byte_index(s: &str, unit: usize) -> usize {
    if unit <= s.len() && s.as_bytes()[..unit].is_ascii() {
        return unit;
    }
    let mut count = 0;
    for (b, c) in s.char_indices() {
        if count >= unit {
            return b;
        }
        count += c.len_utf16();
    }
    s.len()
}

/// `AdvanceStringIndex`: one unit on, or a whole surrogate pair with `u` or `v`.
fn advance(s: &[u16], at: f64, unicode: bool) -> f64 {
    let i = at as usize;
    if unicode && i + 1 < s.len() && (0xD800..0xDC00).contains(&s[i]) && (0xDC00..0xE000).contains(&s[i + 1]) {
        at + 2.0
    } else {
        at + 1.0
    }
}

fn units_str(u: &[u16]) -> V {
    V::from_units(u)
}

impl Interp<'_> {
    /// `ToLength`.
    fn to_length(&self, v: &V) -> R<f64> {
        let n = self.to_num(v)?;
        Ok(if n.is_nan() || n <= 0.0 {
            0.0
        } else {
            n.trunc().min(9007199254740991.0)
        })
    }

    /// The `RegExp` constructor, `called` without `new`. A regular expression is copied with its source and flags
    /// (and its trust: one written in the program stays so); a regexp-like object gives its `source` and `flags`;
    /// anything else is read as text, which is data.
    pub fn regexp_construct(&self, pattern: &V, flags: &V, called: bool) -> R<V> {
        let like = self.is_regexp(pattern)?;
        if called && like && matches!(flags, V::Undef) {
            let ctor = self.get_str(pattern, "constructor")?;
            if matches!(&ctor, V::Obj(c) if matches!(c.0.borrow().kind, Kind::Native("RegExp", _))) {
                return Ok(pattern.clone());
            }
        }
        let own = match pattern {
            V::Obj(o) => match &o.0.borrow().kind {
                Kind::Regex(rx) => Some((V::Str(rx.src.clone()), V::Str(rx.flags.clone()), rx.re.trusted())),
                _ => None,
            },
            _ => None,
        };
        let (src, f, trusted) = match own {
            Some((src, f, trusted)) => (src, if matches!(flags, V::Undef) { f } else { flags.clone() }, trusted),
            None if like => {
                let src = self.get_str(pattern, "source")?;
                let f = match flags {
                    V::Undef => self.get_str(pattern, "flags")?,
                    f => f.clone(),
                };
                (src, f, false)
            }
            None => (pattern.clone(), flags.clone(), false),
        };
        let src = match src {
            V::Undef => Str::from(""),
            v => self.to_str(&v)?,
        };
        let f = match f {
            V::Undef => Str::from(""),
            v => self.to_str(&v)?,
        };
        self.regex_from(&src, &f, trusted)
    }

    /// `Set(R, "lastIndex", v, true)`: a frozen expression refuses with a `TypeError` instead of ignoring it.
    fn put_last_index(&self, rx: &V, v: V) -> R<()> {
        if let V::Obj(o) = rx {
            if o.0.borrow().frozen() {
                return self.type_error("Cannot assign to read only property 'lastIndex' of object");
            }
        }
        self.set(rx, "lastIndex", v)
    }

    /// `lastIndex` set to 0 after a global search of a plain regular expression; nothing to do when it is 0.
    pub fn clear_last_index(&self, rx: &V) -> R<()> {
        if let V::Obj(o) = rx {
            let mut d = o.0.borrow_mut();
            if !d.frozen() {
                if let Kind::Regex(rx) = &mut d.kind {
                    rx.last = LastIndex::At(0);
                    return Ok(());
                }
            }
        }
        self.put_last_index(rx, V::Num(0.0))
    }

    fn regex_this(&self, this: &V, method: &str) -> R<O> {
        match this {
            V::Obj(o) if matches!(o.0.borrow().kind, Kind::Regex(..)) => Ok(o.clone()),
            _ => self.type_error(format!(
                "RegExp.prototype.{method} requires that 'this' be a RegExp object"
            )),
        }
    }

    fn object_this(&self, this: &V, method: &str) -> R<()> {
        match this {
            v if is_object(v) => Ok(()),
            _ => self.type_error(format!(
                "RegExp.prototype.{method} called on a value that is not an object"
            )),
        }
    }

    /// A regular expression whose methods can be run directly: it has no own properties that could replace what
    /// the algorithms read (`exec`, `flags`, …), its `lastIndex` is a number, and it is not sticky.
    pub fn plain_regex(&self, v: &V) -> Option<O> {
        let V::Obj(o) = v else { return None };
        {
            let d = o.0.borrow();
            match &d.kind {
                Kind::Regex(rx)
                    if matches!(rx.last, LastIndex::At(_))
                        && d.props.is_empty()
                        && d.proto.is_none()
                        && !rx.flags.contains('y') => {}
                _ => return None,
            }
        }
        self.regexp_prototype_unchanged().then(|| o.clone())
    }

    /// Whether what the algorithms read from `RegExp.prototype` is still the built-in: nothing is checked until a
    /// script changes some built-in prototype.
    #[inline]
    fn regexp_prototype_unchanged(&self) -> bool {
        // Checked again only after a built-in prototype has changed since the last check that found it unchanged.
        let epoch = self.proto_epoch.get();
        if self.regexp_checked.get() == epoch {
            return true;
        }
        let unchanged = self.regexp_prototype_builtin();
        if unchanged {
            self.regexp_checked.set(epoch);
        }
        unchanged
    }

    #[cold]
    #[inline(never)]
    fn regexp_prototype_builtin(&self) -> bool {
        let Some(p) = self.native("RegExp.prototype").obj().cloned() else {
            return false;
        };
        let d = p.0.borrow();
        let is = |key: &str, native: &str| {
            let found = match d.props.get(key) {
                Some(Slot::Data(f)) => Some(f),
                Some(Slot::Accessor(a)) => a.0.as_ref(),
                None => None,
            };
            matches!(found, Some(V::Obj(f)) if matches!(&f.0.borrow().kind, Kind::Native(n, _) if *n == native))
        };
        is("exec", "re.exec")
            && is("flags", "re.get.flags")
            && ["global", "unicode", "unicodeSets", "sticky", "hasIndices"]
                .iter()
                .all(|k| {
                    matches!(d.props.get(k), Some(Slot::Accessor(a)) if matches!(&a.0, Some(V::Obj(f)) if matches!(&f.0.borrow().kind, Kind::Native(n, _) if n.strip_prefix("re.get.") == Some(*k))))
                })
            && [
                "@@Symbol.match",
                "@@Symbol.matchAll",
                "@@Symbol.replace",
                "@@Symbol.search",
                "@@Symbol.split",
            ]
            .iter()
            .all(|k| match d.props.get(k) {
                Some(Slot::Data(V::Obj(f))) => {
                    matches!(&f.0.borrow().kind, Kind::Native(n, _) if n.strip_prefix("re.") == Some(*k))
                }
                _ => false,
            })
    }

    /// The methods of `RegExp.prototype`.
    pub fn regexp_method(&self, name: &str, this: &V, args: &[V]) -> R<V> {
        let a = |i: usize| args.get(i).cloned().unwrap_or(V::Undef);
        match name {
            "re.exec" => {
                let o = self.regex_this(this, "exec")?;
                let s = self.to_str(&a(0))?;
                self.regexp_builtin_exec(&o, &s)
            }
            "re.test" => {
                self.object_this(this, "test")?;
                let s = self.to_str(&a(0))?;
                if let Some(o) = self.plain_regex(this) {
                    let (re, flags) = parts(&o);
                    if !flags.contains('g') {
                        // Neither the match nor `lastIndex` is wanted: only whether there is one.
                        return Ok(V::Bool(re.is_match(&s)));
                    }
                }
                Ok(V::Bool(!matches!(self.regexp_exec(this, &s)?, V::Null)))
            }
            "re.toString" => {
                self.object_this(this, "toString")?;
                let src = self.get_str(this, "source")?;
                let flags = self.get_str(this, "flags")?;
                Ok(V::Str(Str::from(format!(
                    "/{}/{}",
                    self.to_str(&src)?,
                    self.to_str(&flags)?
                ))))
            }
            "re.@@Symbol.match" => {
                self.object_this(this, "[Symbol.match]")?;
                let s = self.to_str(&a(0))?;
                self.regexp_match(this, &s)
            }
            "re.@@Symbol.matchAll" => {
                self.object_this(this, "[Symbol.matchAll]")?;
                let s = self.to_str(&a(0))?;
                self.regexp_match_all(this, &s)
            }
            "re.@@Symbol.search" => {
                self.object_this(this, "[Symbol.search]")?;
                let s = self.to_str(&a(0))?;
                self.regexp_search(this, &s)
            }
            "re.@@Symbol.replace" => {
                self.object_this(this, "[Symbol.replace]")?;
                let s = self.to_str(&a(0))?;
                self.regexp_replace(this, &s, &a(1))
            }
            "re.@@Symbol.split" => {
                self.object_this(this, "[Symbol.split]")?;
                let s = self.to_str(&a(0))?;
                self.regexp_split(this, &s, &a(1))
            }
            "re.next" => self.regexp_iterator_next(this),
            "re.self" => Ok(this.clone()),
            _ => self.unsupported(name),
        }
    }

    /// `RegExpBuiltinExec`: the match at or after `lastIndex` (exactly at it when sticky), which `lastIndex`
    /// moves past when the expression is global or sticky.
    pub fn regexp_builtin_exec(&self, o: &O, s: &Str) -> R<V> {
        let (re, flags) = parts(o);
        let last = {
            let d = o.0.borrow();
            match (d.props.get("lastIndex"), &d.kind) {
                // Given attributes of its own by `defineProperty`.
                (Some(Slot::Data(v)), _) => v.clone(),
                (_, Kind::Regex(rx)) => rx.last.value(),
                _ => V::Undef,
            }
        };
        let last = self.to_length(&last)?;
        let global = flags.contains('g');
        let sticky = flags.contains('y');
        let target = V::Obj(o.clone());
        let start = if global || sticky { last } else { 0.0 };
        let len = utf16_index(s, s.len()) as f64;
        if start > len {
            if global || sticky {
                self.put_last_index(&target, V::Num(0.0))?;
            }
            return Ok(V::Null);
        }
        let at = byte_index(s, start as usize);
        let found = re
            .captures_at(s, at)
            .filter(|c| !sticky || c.get(0).is_some_and(|m| m.start() == at));
        let Some(c) = found else {
            if global || sticky {
                self.put_last_index(&target, V::Num(0.0))?;
            }
            return Ok(V::Null);
        };
        if global || sticky {
            let end = c.get(0).map_or(0, |m| m.end());
            self.put_last_index(&target, V::Num(utf16_index(s, end) as f64))?;
        }
        Ok(self.match_result(&re, &c, s, flags.contains('d')))
    }

    /// The array `exec` returns: the match and its groups, `index`, `input`, `groups`, and with `d` `indices`.
    pub fn match_result(&self, re: &Re, c: &Caps, s: &Str, indices: bool) -> V {
        let items: Vec<V> = c
            .iter()
            .map(|g| g.map(|g| V::str(g.as_str())).unwrap_or(V::Undef))
            .collect();
        let arr = O::new(Kind::Array(items), None);
        arr.set_own(
            "index",
            V::Num(utf16_index(s, c.get(0).map_or(0, |m| m.start())) as f64),
        );
        arr.set_own("input", V::Str(s.clone()));
        let named = |value: &dyn Fn(&str) -> V| -> V {
            if re.capture_names().next().is_none() {
                return V::Undef;
            }
            // A groups object has no prototype, so a name like `toString` is only ever a group.
            let g = O::new(Kind::Plain, None);
            g.0.borrow_mut().set_bare(true);
            for n in re.capture_names() {
                g.set_own(n, value(n));
            }
            V::Obj(g)
        };
        arr.set_own("groups", named(&|n| c.name(n).map_or(V::Undef, |m| V::str(m.as_str()))));
        if indices {
            let pair = |m: Option<M>| match m {
                Some(m) => self.array(vec![
                    V::Num(utf16_index(s, m.start()) as f64),
                    V::Num(utf16_index(s, m.end()) as f64),
                ]),
                None => V::Undef,
            };
            let list = O::new(Kind::Array(c.iter().map(pair).collect()), None);
            list.set_own("groups", named(&|n| pair(c.name(n))));
            arr.set_own("indices", V::Obj(list));
        }
        V::Obj(arr)
    }

    /// `RegExpExec`: the object's own `exec` when it has another, else the built-in one.
    pub fn regexp_exec(&self, r: &V, s: &Str) -> R<V> {
        let exec = self.get_str(r, "exec")?;
        let builtin = matches!(&exec, V::Obj(f) if matches!(f.0.borrow().kind, Kind::Native("re.exec", _)));
        if !builtin && exec.type_of() == "function" {
            let result = self.call(&exec, r.clone(), vec![V::Str(s.clone())])?;
            if !(is_object(&result) || matches!(result, V::Null)) {
                return self.type_error("exec must return an object or null");
            }
            return Ok(result);
        }
        let o = self.regex_this(r, "exec")?;
        self.regexp_builtin_exec(&o, s)
    }

    fn flags_of(&self, rx: &V) -> R<Str> {
        let f = self.get_str(rx, "flags")?;
        self.to_str(&f)
    }

    /// After an empty match, `lastIndex` moves on by one character so the search does not stop there.
    fn step_past_empty(&self, rx: &V, result: &V, units: &[u16], unicode: bool) -> R<()> {
        let matched = self.get_str(result, "0")?;
        if self.to_str(&matched)?.is_empty() {
            let at = self.get_str(rx, "lastIndex")?;
            let at = self.to_length(&at)?;
            self.put_last_index(rx, V::Num(advance(units, at, unicode)))?;
        }
        Ok(())
    }

    /// `RegExp.prototype[Symbol.match]`.
    fn regexp_match(&self, rx: &V, s: &Str) -> R<V> {
        let flags = self.flags_of(rx)?;
        if !flags.contains('g') {
            return self.regexp_exec(rx, s);
        }
        if let Some(o) = self.plain_regex(rx) {
            let (re, _) = parts(&o);
            let all: Vec<V> = re.find_iter(s).into_iter().map(|m| V::str(m.as_str())).collect();
            self.clear_last_index(rx)?;
            return Ok(if all.is_empty() { V::Null } else { self.array(all) });
        }
        let unicode = flags.contains('u') || flags.contains('v');
        self.put_last_index(rx, V::Num(0.0))?;
        let units = self.units_of(s);
        let mut all = Vec::new();
        loop {
            let result = self.regexp_exec(rx, s)?;
            if matches!(result, V::Null) {
                return Ok(if all.is_empty() { V::Null } else { self.array(all) });
            }
            let m = self.get_str(&result, "0")?;
            all.push(V::Str(self.to_str(&m)?));
            self.step_past_empty(rx, &result, &units, unicode)?;
        }
    }

    /// `RegExp.prototype[Symbol.matchAll]`: every match, read from a copy of the expression.
    fn regexp_match_all(&self, rx: &V, s: &Str) -> R<V> {
        let flags = self.flags_of(rx)?;
        let source = match rx {
            V::Obj(o) => match &o.0.borrow().kind {
                Kind::Regex(rx) => Some((rx.src.clone(), rx.re.trusted())),
                _ => None,
            },
            _ => None,
        };
        let matcher = match source {
            Some((src, trusted)) => self.regex_from(&src, &flags, trusted)?,
            None => {
                let src = self.get_str(rx, "source")?;
                self.regex(&self.to_str(&src)?, &flags)?
            }
        };
        let last = self.get_str(rx, "lastIndex")?;
        let last = self.to_length(&last)?;
        self.put_last_index(&matcher, V::Num(last))?;
        // A RegExp String Iterator: each `next` runs the copy once more.
        let proto = O::new(Kind::Plain, None);
        proto.set_own("next", V::Obj(O::new(Kind::Native("re.next", None), None)));
        proto.set_own("@@Symbol.iterator", V::Obj(O::new(Kind::Native("re.self", None), None)));
        proto.set_own("@@Symbol.toStringTag", V::str("RegExp String Iterator"));
        for k in ["next", "@@Symbol.iterator", "@@Symbol.toStringTag"] {
            proto.hide(k);
        }
        let it = O::new(Kind::Plain, Some(proto));
        let state = vec![
            matcher,
            V::Str(s.clone()),
            V::Bool(flags.contains('g')),
            V::Bool(flags.contains('u') || flags.contains('v')),
        ];
        it.set_own(ITERATOR_STATE, self.array(state));
        it.hide(ITERATOR_STATE);
        Ok(V::Obj(it))
    }

    /// `%RegExpStringIteratorPrototype%.next`.
    fn regexp_iterator_next(&self, this: &V) -> R<V> {
        let state = match this {
            V::Obj(o) => o.plain_get(ITERATOR_STATE),
            _ => None,
        };
        let Some(state) = state else {
            return self.type_error("next called on something that is not a RegExp String Iterator");
        };
        let at = |i: usize| self.get_str(&state, &i.to_string());
        let done = |it: &Interp| -> R<V> {
            it.set(&state, "0", V::Undef)?;
            let r = O::new(Kind::Plain, None);
            r.set_own("value", V::Undef);
            r.set_own("done", V::Bool(true));
            Ok(V::Obj(r))
        };
        let matcher = at(0)?;
        if matches!(matcher, V::Undef) {
            return done(self);
        }
        let s = self.to_str(&at(1)?)?;
        let result = self.regexp_exec(&matcher, &s)?;
        if matches!(result, V::Null) {
            return done(self);
        }
        if at(2)?.truthy() {
            let units = self.units_of(&s);
            self.step_past_empty(&matcher, &result, &units, at(3)?.truthy())?;
        } else {
            self.set(&state, "0", V::Undef)?;
        }
        let r = O::new(Kind::Plain, None);
        r.set_own("value", result);
        r.set_own("done", V::Bool(false));
        Ok(V::Obj(r))
    }

    /// `RegExp.prototype[Symbol.search]`: where the first match starts; `lastIndex` is left as it was.
    fn regexp_search(&self, rx: &V, s: &Str) -> R<V> {
        if let Some(o) = self.plain_regex(rx) {
            let (re, _) = parts(&o);
            return Ok(V::Num(re.find(s).map_or(-1.0, |m| utf16_index(s, m.start()) as f64)));
        }
        let previous = self.get_str(rx, "lastIndex")?;
        if !matches!(previous, V::Num(n) if n == 0.0 && n.is_sign_positive()) {
            self.put_last_index(rx, V::Num(0.0))?;
        }
        let result = self.regexp_exec(rx, s)?;
        let current = self.get_str(rx, "lastIndex")?;
        if !same_value(&current, &previous) {
            self.put_last_index(rx, previous)?;
        }
        match result {
            V::Null => Ok(V::Num(-1.0)),
            r => self.get_str(&r, "index"),
        }
    }

    /// `RegExp.prototype[Symbol.replace]`.
    fn regexp_replace(&self, rx: &V, s: &Str, replace: &V) -> R<V> {
        let functional = replace.type_of() == "function";
        let template = if functional { None } else { Some(self.to_str(replace)?) };
        let flags = self.flags_of(rx)?;
        let global = flags.contains('g');
        let unicode = flags.contains('u') || flags.contains('v');
        if global {
            self.put_last_index(rx, V::Num(0.0))?;
        }
        let units = self.units_of(s);
        let mut results = Vec::new();
        loop {
            let result = self.regexp_exec(rx, s)?;
            if matches!(result, V::Null) {
                break;
            }
            results.push(result.clone());
            if !global {
                break;
            }
            self.step_past_empty(rx, &result, &units, unicode)?;
        }
        let len = units.len();
        let mut out: Vec<u16> = Vec::with_capacity(len);
        let mut next = 0usize;
        for result in results {
            let n = self.get_str(&result, "length")?;
            let captures_len = (self.to_length(&n)? as usize).saturating_sub(1);
            let matched = self.get_str(&result, "0")?;
            let matched = self.to_str(&matched)?;
            let matched_units: Vec<u16> = matched.encode_utf16().collect();
            let position = self.get_str(&result, "index")?;
            let position = self.to_num(&position)?;
            let position = if position.is_nan() { 0.0 } else { position.trunc() }.clamp(0.0, len as f64) as usize;
            let mut captures = Vec::with_capacity(captures_len);
            for i in 1..=captures_len {
                let c = self.get_str(&result, &i.to_string())?;
                captures.push(if matches!(c, V::Undef) {
                    V::Undef
                } else {
                    V::Str(self.to_str(&c)?)
                });
            }
            let named = self.get_str(&result, "groups")?;
            let replacement: Vec<u16> = match &template {
                None => {
                    let mut args = vec![V::Str(matched.clone())];
                    args.extend(captures);
                    args.push(V::Num(position as f64));
                    args.push(V::Str(s.clone()));
                    if !matches!(named, V::Undef) {
                        args.push(named);
                    }
                    let r = self.call(replace, V::Undef, args)?;
                    self.to_str(&r)?.encode_utf16().collect()
                }
                Some(t) => {
                    let named = match named {
                        V::Undef => None,
                        V::Null => return self.type_error("Cannot convert null to object"),
                        v => Some(v),
                    };
                    self.substitution(&matched_units, &units, position, &captures, named.as_ref(), t)?
                }
            };
            if position >= next {
                out.extend_from_slice(&units[next..position]);
                out.extend(replacement);
                next = position + matched_units.len();
            }
        }
        if next < len {
            out.extend_from_slice(&units[next..]);
        }
        Ok(units_str(&out))
    }

    /// `GetSubstitution`: a replacement template filled in for one match.
    fn substitution(
        &self,
        matched: &[u16],
        s: &[u16],
        position: usize,
        captures: &[V],
        named: Option<&V>,
        template: &str,
    ) -> R<Vec<u16>> {
        let t: Vec<u16> = template.encode_utf16().collect();
        let mut out = Vec::with_capacity(t.len());
        let digit = |u: Option<&u16>| {
            u.filter(|&&c| (b'0' as u16..=b'9' as u16).contains(&c))
                .map(|&c| (c - b'0' as u16) as usize)
        };
        let mut i = 0;
        while i < t.len() {
            if t[i] != b'$' as u16 || i + 1 >= t.len() {
                out.push(t[i]);
                i += 1;
                continue;
            }
            let next = t[i + 1];
            if next == b'$' as u16 {
                out.push(b'$' as u16);
                i += 2;
            } else if next == b'&' as u16 {
                out.extend_from_slice(matched);
                i += 2;
            } else if next == b'`' as u16 {
                out.extend_from_slice(&s[..position.min(s.len())]);
                i += 2;
            } else if next == b'\'' as u16 {
                let tail = (position + matched.len()).min(s.len());
                out.extend_from_slice(&s[tail..]);
                i += 2;
            } else if let Some(d1) = digit(t.get(i + 1)) {
                let (mut index, mut width) = match digit(t.get(i + 2)) {
                    Some(d2) => (d1 * 10 + d2, 3),
                    None => (d1, 2),
                };
                if index > captures.len() && width == 3 {
                    index = d1;
                    width = 2;
                }
                if (1..=captures.len()).contains(&index) {
                    if let V::Str(c) = &captures[index - 1] {
                        out.extend(c.encode_utf16());
                    }
                } else {
                    out.extend_from_slice(&t[i..i + width]);
                }
                i += width;
            } else if next == b'<' as u16 {
                let close = t[i + 2..].iter().position(|&c| c == b'>' as u16);
                match (named, close) {
                    (Some(groups), Some(end)) => {
                        let name = String::from_utf16_lossy(&t[i + 2..i + 2 + end]);
                        let v = self.get_str(groups, &name)?;
                        if !matches!(v, V::Undef) {
                            out.extend(self.to_str(&v)?.encode_utf16());
                        }
                        i += 3 + end;
                    }
                    _ => {
                        out.extend_from_slice(&t[i..i + 2]);
                        i += 2;
                    }
                }
            } else {
                out.push(t[i]);
                i += 1;
            }
        }
        Ok(out)
    }

    /// `RegExp.prototype[Symbol.split]`.
    fn regexp_split(&self, rx: &V, s: &Str, limit: &V) -> R<V> {
        let flags = self.flags_of(rx)?;
        let unicode = flags.contains('u') || flags.contains('v');
        let sticky_flags = if flags.contains('y') {
            flags.to_string()
        } else {
            format!("{flags}y")
        };
        let splitter = self.construct(
            &self.native("RegExp"),
            vec![rx.clone(), V::Str(Str::from(sticky_flags))],
        )?;
        let lim = match limit {
            V::Undef => u32::MAX,
            l => to_uint32(self.to_num(l)?),
        };
        let mut parts: Vec<V> = Vec::new();
        if lim == 0 {
            return Ok(self.array(parts));
        }
        let units = self.units_of(s);
        let size = units.len();
        if size == 0 {
            if matches!(self.regexp_exec(&splitter, s)?, V::Null) {
                parts.push(V::Str(s.clone()));
            }
            return Ok(self.array(parts));
        }
        let (mut p, mut q) = (0usize, 0usize);
        while q < size {
            self.put_last_index(&splitter, V::Num(q as f64))?;
            let z = self.regexp_exec(&splitter, s)?;
            if matches!(z, V::Null) {
                q = advance(&units, q as f64, unicode) as usize;
                continue;
            }
            let e = self.get_str(&splitter, "lastIndex")?;
            let e = (self.to_length(&e)? as usize).min(size);
            if e == p {
                q = advance(&units, q as f64, unicode) as usize;
                continue;
            }
            parts.push(units_str(&units[p..q]));
            if parts.len() == lim as usize {
                return Ok(self.array(parts));
            }
            p = e;
            let n = self.get_str(&z, "length")?;
            let captures = (self.to_length(&n)? as usize).saturating_sub(1);
            for i in 1..=captures {
                parts.push(self.get_str(&z, &i.to_string())?);
                if parts.len() == lim as usize {
                    return Ok(self.array(parts));
                }
            }
            q = p;
        }
        parts.push(units_str(&units[p..size]));
        Ok(self.array(parts))
    }
}

/// An object in the language's sense: symbols and BigInts are kept as objects here but are primitives there.
fn is_object(v: &V) -> bool {
    matches!(v.type_of(), "object" | "function")
}

/// `SameValue`: `NaN` is itself, and `0` is not `-0`.
fn same_value(a: &V, b: &V) -> bool {
    match (a, b) {
        (V::Num(x), V::Num(y)) => {
            (x.is_nan() && y.is_nan()) || (x == y && x.is_sign_negative() == y.is_sign_negative())
        }
        _ => super::value::strict_eq(a, b),
    }
}

/// `ToUint32`.
pub fn to_uint32(n: f64) -> u32 {
    if !n.is_finite() {
        return 0;
    }
    n.trunc().rem_euclid(4294967296.0) as u32
}

fn parts(o: &O) -> (Rc<Re>, Str) {
    match &o.0.borrow().kind {
        Kind::Regex(rx) => (rx.re.clone(), rx.flags.clone()),
        _ => unreachable!("not a regular expression"),
    }
}

impl Interp<'_> {
    /// `IsRegExp`: an object whose `Symbol.match` says so, or a regular expression.
    fn is_regexp(&self, v: &V) -> R<bool> {
        let V::Obj(o) = v else { return Ok(false) };
        if !is_object(v) {
            return Ok(false);
        }
        let m = self.get_str(v, "@@Symbol.match")?;
        if !matches!(m, V::Undef) {
            return Ok(m.truthy());
        }
        Ok(matches!(o.0.borrow().kind, Kind::Regex(..)))
    }

    /// The part of `match`, `matchAll`, `replace`, `replaceAll`, `search` and `split` of `String.prototype` that a
    /// pattern answers itself: an object with the method for it (`Symbol.replace`, …) is asked, and a string is
    /// read as a pattern by `match`, `matchAll` and `search`. `None` leaves the rest to the string's own
    /// algorithm, which also runs a plain regular expression without asking it.
    pub fn string_regexp(&self, name: &str, this: &V, args: &[V]) -> R<Option<V>> {
        if this.is_nullish() {
            return self.type_error(format!("String.prototype.{} called on null or undefined", &name[2..]));
        }
        let a = |i: usize| args.get(i).cloned().unwrap_or(V::Undef);
        let pattern = a(0);
        let symbol = match name {
            "s.match" => "@@Symbol.match",
            "s.matchAll" => "@@Symbol.matchAll",
            "s.replace" | "s.replaceAll" => "@@Symbol.replace",
            "s.search" => "@@Symbol.search",
            _ => "@@Symbol.split",
        };
        if !pattern.is_nullish() {
            if matches!(name, "s.replaceAll" | "s.matchAll") && self.is_regexp(&pattern)? {
                let flags = self.get_str(&pattern, "flags")?;
                if flags.is_nullish() {
                    return self.type_error("flags of a RegExp is null or undefined");
                }
                if !self.to_str(&flags)?.contains('g') {
                    return self.type_error(format!(
                        "String.prototype.{} called with a non-global RegExp argument",
                        &name[2..]
                    ));
                }
            }
            if name != "s.matchAll" && self.plain_regex(&pattern).is_some() {
                return Ok(None);
            }
            if is_object(&pattern) {
                let method = self.get_str(&pattern, symbol)?;
                if !method.is_nullish() {
                    if method.type_of() != "function" {
                        return self.type_error(format!("{} is not a function", &symbol[2..]));
                    }
                    let mut list = vec![this.clone()];
                    list.extend(args.iter().skip(1).take(1).cloned());
                    return self.call(&method, pattern, list).map(Some);
                }
            }
        }
        if !matches!(name, "s.match" | "s.matchAll" | "s.search") {
            return Ok(None);
        }
        let s = self.to_str(this)?;
        let src = match pattern {
            V::Undef => Str::from(""),
            p => self.to_str(&p)?,
        };
        let rx = self.regex(&src, if name == "s.matchAll" { "g" } else { "" })?;
        let method = format!("re.{symbol}");
        let method = super::builtins::method_for(&rx, &method[3..]).unwrap_or("re.exec");
        self.regexp_method(method, &rx, &[V::Str(s)]).map(Some)
    }
}

#[cfg(test)]
mod flat_tests {
    use super::Re;
    use std::time::{Duration, Instant};

    fn build(src: &str) -> std::rc::Rc<Re> {
        match Re::new(src, "i", false) {
            Ok(re) => re,
            Err(_) => panic!("{src} is refused"),
        }
    }

    #[test]
    fn a_routes_trailing_lookahead_finds_the_match_a_lookahead_would() {
        let re = build(r"^/docs(?:(?=\/|$))");
        let spans = |re: &Re, hay: &str| {
            re.captures(hay)
                .map(|c| (c.get(0).unwrap().start(), c.get(0).unwrap().end()))
        };
        assert_eq!(spans(&re, "/docs"), Some((0, 5)));
        assert_eq!(spans(&re, "/docs/x"), Some((0, 5)));
        assert_eq!(spans(&re, "/DOCS/x"), Some((0, 5)));
        assert_eq!(spans(&re, "/docsx"), None);
        let re = build(r"^/a/([^\/]+)(?:(?=\/|$))");
        let c = re.captures("/a/b/c").unwrap();
        assert_eq!(
            (c.get(0).unwrap().as_str(), c.get(1).unwrap().as_str(), c.len()),
            ("/a/b", "b", 2)
        );
        // A prefix that itself ends with a slash: the lookahead sees the next one, or the end.
        let re = build(r"^/a/(?:(?=\/|$))");
        assert_eq!(spans(&re, "/a/"), Some((0, 3)));
        assert_eq!(spans(&re, "/a//"), Some((0, 3)));
        assert_eq!(spans(&re, "/a/b"), None);
        assert!(re.find("/a//").is_some_and(|m| m.end() == 3));
    }

    #[test]
    fn what_needs_the_backtracking_engine_is_refused_and_the_rest_cannot_run_away() {
        // A lookahead anywhere but the end, a back-reference, or the lookahead followed by more.
        for bad in [
            r"^(?=a*b)a*",
            r"^(a)\1",
            r"^a(?=b)",
            r"^/a(?:(?=\/|$))x",
            r"(?<=a)b",
            r"^a(?!b)(?:(?=\/|$))",
        ] {
            assert!(Re::new(bad, "i", false).is_err(), "{bad}");
        }
        let long = format!("/{}!", "a".repeat(4_000));
        let optional = r"/?([^\/]+)?";
        let patterns = [
            format!("^{}(?:(?=\\/|$))", optional.repeat(20)),
            r"^(a|a)+(?:(?=\/|$))".to_string(),
            r"^(a*)*(?:(?=\/|$))".to_string(),
            r"^(?:a|aa)+(?:(?=\/|$))".to_string(),
        ];
        for pattern in patterns {
            let started = Instant::now();
            let re = build(&pattern);
            let _ = re.is_match(&long);
            let _ = re.captures(&long);
            assert!(
                started.elapsed() < Duration::from_millis(50),
                "{pattern}: {:?}",
                started.elapsed()
            );
        }
    }
}

#[cfg(test)]
mod prefilter_tests {
    use super::*;

    fn linear(src: &str, flags: &str) -> Linear {
        let rust = super::super::regexp_syntax::translate(src, flags, None)
            .ok()
            .unwrap()
            .rust;
        Linear::build(&rust, 1 << 24).unwrap()
    }

    fn usual(src: &str, flags: &str) -> regex_automata::meta::Regex {
        let rust = super::super::regexp_syntax::translate(src, flags, None)
            .ok()
            .unwrap()
            .rust;
        regex_automata::meta::Regex::new(&rust).unwrap()
    }

    #[test]
    fn a_pattern_whose_prefilter_is_large_searches_without_it_and_finds_the_same_matches() {
        let src =
            r"\.(pdf|zip|rar|7z|gz|dmg|exe|msi|apk|docx?|xlsx?|pptx?|csv|txt|rtf|odt|ods|mp3|mp4|mov|avi|epub|mobi)$";
        let (small, big) = (linear(src, "i"), usual(src, "i"));
        assert!(
            small.0.memory_usage() + 100_000 < big.memory_usage(),
            "{} and {}",
            small.0.memory_usage(),
            big.memory_usage()
        );
        for hay in [
            "/files/report.PDF",
            "a.b.c.Docx",
            "/x.pdf/y",
            "no-extension",
            "notes.txt.bak",
            "archive.tar.gz",
            ".Mp4",
        ] {
            let want = big.find(hay).map(|m| (m.start(), m.end()));
            assert_eq!(small.find_at(hay, 0), want, "{hay}");
            assert_eq!(small.is_match_at(hay, 0), want.is_some(), "{hay}");
        }
    }

    #[test]
    fn a_small_pattern_keeps_its_prefilter() {
        let src = r#"<!--[\s\S]*?-->|<![^>]*>|<\/?([a-zA-Z][a-zA-Z0-9-]*)"#;
        assert_eq!(linear(src, "").0.memory_usage(), usual(src, "").memory_usage());
    }
}

#[cfg(test)]
mod forget_tests {
    use super::*;

    #[test]
    fn a_pattern_let_go_is_compiled_again_by_its_next_search() {
        let made = [
            (r"a+(b)?", "", true),
            (r"(?<=x)y", "", true),
            (r"^/shop(?=\/|$)", "", false),
            (r"\p{Lu}", "u", true),
        ]
        .map(|(src, flags, trusted)| Re::new(src, flags, trusted).ok().unwrap());
        let found = |re: &Rc<Re>| {
            ["caab", "xy", "/shop/a", "\u{416}"]
                .map(|hay| re.captures(hay).map(|c| c.get(0).map(|m| (m.start(), m.end()))))
        };
        let before = made.each_ref().map(found);
        assert_eq!(before[0][0], Some(Some((1, 4))));
        // SAFETY: nothing on this thread is searching.
        assert_eq!(unsafe { forget_engines() }, 4);
        assert!(made.iter().all(|re| re.engine.get().is_none()));
        assert_eq!(made.each_ref().map(found), before);
        // Compiled again, a pattern stays, and works on once the memory of its searches is gone.
        // SAFETY: as above.
        assert_eq!(unsafe { forget_engines() }, 0);
        assert!(made.iter().all(|re| re.engine.get().is_some()));
        assert_eq!(made.each_ref().map(found), before);
    }
}
