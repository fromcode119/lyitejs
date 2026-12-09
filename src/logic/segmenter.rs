//! `Intl.Segmenter`: options read as V8 reads them, and graphemes, words and sentences found as ICU 78's break
//! iterators find them (`icu_brk`), with the rules and dictionaries of the locale from the data file.

use super::icu_brk::Rules;
use super::interp::{Interp, R};
use super::intl_number as engine;
use super::value::{IntlState, Kind, O, V};
use crate::logic::jstr::Str;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::OnceLock;

const SERVICE: &str = "Intl.Segmenter";
const SEGMENTS: &str = "Intl.Segments";
const ITERATOR: &str = "Intl.SegmentIterator";
const GRANULARITIES: [&str; 3] = ["grapheme", "word", "sentence"];
/// ICU's `en_US_POSIX`, one of the locales a segmenter is available in, and the only one with its extension.
const POSIX: &str = "-u-va-posix";

/// A locale as a segmenter's state writes it: an available locale, or that of `en_US_POSIX`.
fn locale_of(text: &str) -> Option<&'static str> {
    match text.strip_suffix(POSIX) {
        Some("en-US") => Some("en-US-u-va-posix"),
        Some(_) => None,
        None => engine::resolve(text),
    }
}

/// The rules a locale breaks a granularity with: the `boundaries` of its `brkitr` bundle, inherited.
fn rules(locale: &str, granularity: usize) -> Result<&'static Rules, String> {
    static CACHE: OnceLock<std::sync::Mutex<HashMap<String, &'static Rules>>> = OnceLock::new();
    let key = ["grapheme", "word", "sentence"][granularity];
    let icu = match locale.strip_suffix(POSIX) {
        Some(base) => format!("{}_POSIX", base.replace('-', "_")),
        None => locale.replace('-', "_"),
    };
    let file = super::icu_data::lookup("brkitr", &icu, &format!("boundaries/{key}"))?
        .and_then(|r| r.string())
        .ok_or_else(|| format!("no {key} rules for {locale}"))?;
    let cache = CACHE.get_or_init(Default::default);
    let mut map = cache.lock().map_err(|_| "the rules cache".to_string())?;
    if let Some(r) = map.get(&file) {
        return Ok(r);
    }
    let bytes = super::icu_data::get(&format!("brkitr/{file}"))?.ok_or_else(|| format!("no brkitr/{file}"))?;
    let rules: &'static Rules = Box::leak(Box::new(Rules::open(bytes).ok_or_else(|| format!("brkitr/{file}"))?));
    map.insert(file, rules);
    Ok(rules)
}

/// A `Segments` object's text, as its state writes it and in UTF-16, and every boundary after its start with its
/// rule status; its iterators share it.
struct Segmented {
    granularity: usize,
    input: Str,
    units: Rc<[u16]>,
    marks: Vec<(usize, i32)>,
}

fn encode(granularity: usize, locale: &str, input: &str) -> String {
    format!("{granularity}\u{0}{locale}\u{0}{input}")
}

impl Interp<'_> {
    /// `Intl.Segmenter.supportedLocalesOf(locales, options)`.
    pub fn segmenter_supported_locales(&self, locales: &V, options: &V) -> R<V> {
        let requested = self.dtf_requested(locales)?;
        // `CoerceOptionsToObject`: `undefined` is no options, `null` cannot be an object.
        if matches!(options, V::Null) {
            return self.type_error("Intl.Segmenter.supportedLocalesOf called on null or undefined");
        }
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

    /// `new Intl.Segmenter(locales, options)`.
    pub fn construct_segmenter(&self, args: &[V]) -> R<V> {
        let a = |i: usize| args.get(i).cloned().unwrap_or(V::Undef);
        let requested = self.dtf_requested(&a(0))?;
        let options = match a(1) {
            V::Undef => {
                let o = O::new(Kind::Plain, None);
                o.0.borrow_mut().set_bare(true);
                V::Obj(o)
            }
            o @ V::Obj(_) => o,
            _ => return self.type_error("Options must be an object"),
        };
        self.dtf_option(&options, "localeMatcher", &["lookup", "best fit"], SERVICE)?;
        let locale = requested
            .iter()
            .find_map(|r| {
                let l = engine::resolve(&r.tag)?;
                Some(if l == "en-US" && r.keyword("va").as_deref() == Some("posix") {
                    "en-US-u-va-posix"
                } else {
                    l
                })
            })
            .unwrap_or("en-US");
        let granularity = self.dtf_option(&options, "granularity", &GRANULARITIES, SERVICE)?;
        let g = GRANULARITIES
            .iter()
            .position(|s| Some(*s) == granularity.as_deref())
            .unwrap_or(0);
        Ok(self.intl_object(SERVICE, "Intl.Segmenter.prototype", format!("{locale} {g}")))
    }

    fn segmenter_of(&self, this: &V, method: &str) -> R<(&'static str, usize)> {
        let state = self.intl_state(this, SERVICE, method)?;
        let mut p = state.state.split(' ');
        let decoded = p
            .next()
            .and_then(locale_of)
            .zip(p.next().and_then(|g| g.parse::<usize>().ok()));
        // The state is only ever written by the constructor; the range is checked all the same.
        match decoded {
            Some((l, g)) if g < GRANULARITIES.len() => Ok((l, g)),
            _ => self.type_error("incompatible receiver"),
        }
    }

    /// The text and boundaries of a `Segments` object or its iterator: found the first time, kept after.
    fn segmented(&self, this: &V, service: &'static str, method: &str) -> R<(Rc<IntlState>, Rc<Segmented>)> {
        let Some(state) = this.obj().and_then(|o| o.intl(service)) else {
            return self.type_error(format!(
                "Method {method} called on incompatible receiver {}",
                self.describe(this)
            ));
        };
        let kept = state
            .cache
            .borrow()
            .clone()
            .and_then(|c| c.downcast::<Segmented>().ok());
        if let Some(s) = kept {
            return Ok((state, s));
        }
        let mut p = state.state.splitn(3, '\u{0}');
        let decoded = p
            .next()
            .and_then(|g| g.parse::<usize>().ok())
            .filter(|g| *g < GRANULARITIES.len())
            .zip(p.next().and_then(locale_of))
            .zip(p.next());
        let Some(((granularity, locale), input)) = decoded else {
            return self.type_error("incompatible receiver");
        };
        let rules = match rules(locale, granularity) {
            Ok(r) => r,
            Err(what) => return self.unsupported(format!("Intl.Segmenter: {what}")),
        };
        let input: Str = Str::from(input);
        let units = self.units_of(&input);
        let marks = rules.boundaries(&units, granularity == 1);
        let s = Rc::new(Segmented {
            granularity,
            input,
            units,
            marks,
        });
        *state.cache.borrow_mut() = Some(s.clone());
        Ok((state, s))
    }

    /// A segment data object: `segment`, `index`, `input` and, for words, `isWordLike`.
    fn segment_data(&self, s: &Segmented, start: usize, end: usize, status: i32) -> V {
        let o = O::new(Kind::Plain, self.native("Object.prototype").obj().cloned());
        o.set_own("segment", V::from_units(&s.units[start..end]));
        o.set_own("index", V::Num(start as f64));
        o.set_own("input", V::Str(s.input.clone()));
        if s.granularity == 1 {
            // ICU's word statuses below 100 are those of no word: spaces, punctuation.
            o.set_own("isWordLike", V::Bool(status >= 100));
        }
        V::Obj(o)
    }

    /// The methods of `Intl.Segmenter` instances, of `Segments` objects and of their iterators.
    pub fn segmenter_method(&self, name: &str, this: &V, args: &[V]) -> R<V> {
        let a = |i: usize| args.get(i).cloned().unwrap_or(V::Undef);
        match name {
            "intl.seg.segment" => {
                let (l, g) = self.segmenter_of(this, "segment")?;
                let input = self.to_str(&a(0))?;
                let o = O::new(
                    Kind::Intl(IntlState::new(SEGMENTS, encode(g, l, &input))),
                    Some(self.segments_prototype()),
                );
                Ok(V::Obj(o))
            }
            "intl.seg.resolvedOptions" => {
                let (l, g) = self.segmenter_of(this, "resolvedOptions")?;
                let o = O::new(Kind::Plain, self.native("Object.prototype").obj().cloned());
                o.set_own("locale", V::str(l));
                o.set_own("granularity", V::str(GRANULARITIES[g]));
                Ok(V::Obj(o))
            }
            "intl.segs.containing" => {
                let (_, s) = self.segmented(this, SEGMENTS, "%Segments.prototype%.containing")?;
                let n = self.to_num(&a(0))?;
                let n = if n.is_nan() { 0.0 } else { n.trunc() };
                if n < 0.0 || n >= s.units.len() as f64 {
                    return Ok(V::Undef);
                }
                let n = n as usize;
                // The first boundary after `n` ends the segment, the one before it (or the start) begins it.
                let i = s.marks.partition_point(|(b, _)| *b <= n);
                let start = if i == 0 { 0 } else { s.marks[i - 1].0 };
                let Some(&(end, status)) = s.marks.get(i) else {
                    return Ok(V::Undef);
                };
                Ok(self.segment_data(&s, start, end, status))
            }
            "intl.segs.iterator" => {
                let (state, s) = self.segmented(this, SEGMENTS, "%Segments.prototype%[@@iterator]")?;
                let it = IntlState::new(ITERATOR, state.state.clone());
                *it.cache.borrow_mut() = Some(s);
                Ok(V::Obj(O::new(Kind::Intl(it), Some(self.segment_iterator_prototype()))))
            }
            "intl.segit.next" => {
                let (state, s) = self.segmented(this, ITERATOR, "%SegmentIterator.prototype%.next")?;
                let at = state.cursor.get();
                let Some(&(end, status)) = s.marks.get(at) else {
                    return Ok(self.iter_result(V::Undef, true));
                };
                let start = if at == 0 { 0 } else { s.marks[at - 1].0 };
                state.cursor.set(at + 1);
                Ok(self.iter_result(self.segment_data(&s, start, end, status), false))
            }
            _ => self.unsupported(format!("Intl.Segmenter: {name}")),
        }
    }

    /// `%SegmentsPrototype%`: `containing` and `[Symbol.iterator]`.
    fn segments_prototype(&self) -> O {
        self.gen_intrinsic(
            "%SegmentsPrototype%",
            self.native("Object.prototype").obj().cloned(),
            |p| {
                self.builtin_method(p, "containing", "intl.segs.containing", 1);
                self.builtin_method(p, "@@Symbol.iterator", "intl.segs.iterator", 0);
            },
        )
    }

    /// `%SegmentIteratorPrototype%`: `next`, above `%IteratorPrototype%`.
    fn segment_iterator_prototype(&self) -> O {
        let parent = self.iterator_prototype();
        self.gen_intrinsic("%SegmentIteratorPrototype%", Some(parent), |p| {
            self.builtin_method(p, "next", "intl.segit.next", 0);
            super::intrinsics::put(
                p,
                "@@Symbol.toStringTag",
                V::str("Segmenter String Iterator"),
                super::value::NO_ENUM | super::value::NO_WRITE,
            );
        })
    }
}
