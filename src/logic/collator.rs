//! `Intl.Collator` and `String.prototype.localeCompare`: options and locales resolved as V8 resolves them
//! (`js-collator.cc`), and text ordered by the collation of `collation`, over ICU 78.3's own collation data.

use super::collation::{self as coll, Settings, Tailoring};
use super::date_format::Requested;
use super::interp::{Interp, R};
use super::value::{Kind, O, V};
use crate::logic::jstr::Str;
use std::cell::RefCell;
use std::cmp::Ordering;
use std::collections::{BTreeSet, HashMap};
use std::sync::OnceLock;

const SERVICE: &str = "Intl.Collator";
const SENSITIVITIES: [&str; 4] = ["base", "accent", "case", "variant"];
const CASE_FIRSTS: [&str; 3] = ["upper", "lower", "false"];

/// A collation type as ICU names it, from its BCP 47 name.
fn legacy_type(bcp: &str) -> String {
    match bcp {
        "phonebk" => "phonebook",
        "trad" => "traditional",
        "dict" => "dictionary",
        "gb2312" => "gb2312han",
        other => other,
    }
    .to_string()
}

/// A collation type as BCP 47 names it.
fn bcp_type(legacy: &str) -> &str {
    match legacy {
        "phonebook" => "phonebk",
        "traditional" => "trad",
        "dictionary" => "dict",
        "gb2312han" => "gb2312",
        other => other,
    }
}

/// An ICU locale id as a language tag: `en_US_POSIX` is `en-US-u-va-posix`.
fn tag_of_id(id: &str) -> String {
    match id.strip_suffix("_POSIX") {
        Some(base) => format!("{}-u-va-posix", base.replace('_', "-")),
        None => id.replace('_', "-"),
    }
}

/// A language tag (without keywords other than `va-posix`) as an ICU locale id.
fn id_of_tag(tag: &str) -> String {
    match tag.strip_suffix("-u-va-posix") {
        Some(base) => format!("{}_POSIX", base.replace('-', "_")),
        None => tag.replace('-', "_"),
    }
}

/// The locales a collator is available in, as V8 lists them: ICU's installed collation locales, and each one with a
/// script and a region also without its script.
fn available() -> Result<&'static BTreeSet<String>, String> {
    static SET: OnceLock<Result<BTreeSet<String>, String>> = OnceLock::new();
    SET.get_or_init(|| {
        let index = super::icu_data::bundle("coll", "res_index")?.ok_or("the ICU data has no collation index")?;
        let mut set = BTreeSet::new();
        for id in index
            .root()
            .get("InstalledLocales")
            .map(|t| t.keys())
            .unwrap_or_default()
        {
            if id == "root" {
                continue;
            }
            let tag = tag_of_id(&id);
            let parts: Vec<&str> = tag.split('-').collect();
            if parts.len() == 3 && parts[1].len() == 4 && parts[2].len() == 2 {
                set.insert(format!("{}-{}", parts[0], parts[2]));
            }
            set.insert(tag);
        }
        Ok(set)
    })
    .as_ref()
    .map_err(|e| e.clone())
}

/// `BestAvailableLocale`: the longest available prefix of a tag.
fn best_available(tag: &str) -> Result<Option<&'static str>, String> {
    let set = available()?;
    let mut candidate = tag;
    loop {
        if let Some(found) = set.get(candidate) {
            return Ok(Some(found.as_str()));
        }
        let Some(mut i) = candidate.rfind('-') else {
            return Ok(None);
        };
        if i >= 2 && candidate.as_bytes()[i - 2] == b'-' {
            i -= 2;
        }
        candidate = &candidate[..i];
    }
}

/// The collation types a locale has, as `Collator::getKeywordValuesForLocale` lists them for it and its parents.
fn types_of(id: &str) -> Result<Vec<String>, String> {
    coll::types_in_chain(id)
}

/// What a collator was resolved to: as much as its resolved options show, and what it compares with.
struct Resolved {
    locale: String,
    usage: usize,
    collation: String,
    bundle: String,
    kind: String,
    sensitivity: Option<usize>,
    ignore_punctuation: Option<bool>,
    numeric: Option<bool>,
    case_first: Option<usize>,
}

impl Resolved {
    /// The state kept in the collator: fields separated by tabs.
    fn encode(&self) -> String {
        let tri = |b: Option<bool>| match b {
            None => "-",
            Some(true) => "1",
            Some(false) => "0",
        };
        let idx = |i: Option<usize>| i.map_or("-".to_string(), |i| i.to_string());
        format!(
            "{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}",
            self.locale,
            self.usage,
            self.collation,
            self.bundle,
            self.kind,
            idx(self.sensitivity),
            tri(self.ignore_punctuation),
            tri(self.numeric),
            idx(self.case_first)
        )
    }

    /// The state read back, every field checked; `None` for anything a constructor could not have written.
    fn decode(state: &str) -> Option<Resolved> {
        let f: Vec<&str> = state.split('\t').collect();
        if f.len() != 9 {
            return None;
        }
        let tri = |s: &str| match s {
            "-" => Some(None),
            "1" => Some(Some(true)),
            "0" => Some(Some(false)),
            _ => None,
        };
        let idx = |s: &str, n: usize| match s {
            "-" => Some(None),
            s => s.parse::<usize>().ok().filter(|i| *i < n).map(Some),
        };
        let usage = f[1].parse::<usize>().ok().filter(|u| *u < 2)?;
        Some(Resolved {
            locale: f[0].to_string(),
            usage,
            collation: f[2].to_string(),
            bundle: f[3].to_string(),
            kind: f[4].to_string(),
            sensitivity: idx(f[5], SENSITIVITIES.len())?,
            ignore_punctuation: tri(f[6])?,
            numeric: tri(f[7])?,
            case_first: idx(f[8], CASE_FIRSTS.len())?,
        })
    }

    /// The tailoring and the settings V8 gives the ICU collator.
    fn settings(&self) -> Result<Option<(&'static Tailoring, Settings)>, String> {
        let Some(t) = coll::tailoring(&self.bundle, &self.kind)? else {
            return Ok(None);
        };
        let mut s = t.settings;
        if let Some(n) = self.numeric {
            s.set_flag(coll::NUMERIC, n);
        }
        if let Some(c) = self.case_first {
            s.set_case_first(match CASE_FIRSTS[c] {
                "lower" => 1,
                "upper" => 2,
                _ => 0,
            });
        }
        match self.sensitivity.map(|i| SENSITIVITIES[i]) {
            Some("base") => s.set_strength(coll::PRIMARY),
            Some("accent") => s.set_strength(coll::SECONDARY),
            Some("case") => {
                s.set_strength(coll::PRIMARY);
                s.set_flag(coll::CASE_LEVEL, true);
            }
            Some(_) => s.set_strength(coll::TERTIARY),
            None => {}
        }
        if let Some(ip) = self.ignore_punctuation {
            s.set_shifted(ip);
        }
        Ok(Some((t, s)))
    }
}

/// The value of a `kn` keyword as ICU keeps it: true or false, or `None` for a value it does not know.
fn kn_value(v: &str) -> Option<bool> {
    match v {
        "" | "true" | "yes" => Some(true),
        "false" | "no" => Some(false),
        _ => None,
    }
}

impl Interp<'_> {
    fn collator_error<T>(&self, e: String) -> R<T> {
        self.unsupported(format!("Intl.Collator, whose data could not be read ({e})"))
    }

    /// `Intl.Collator.supportedLocalesOf(locales, options)`.
    pub fn collator_supported_locales(&self, locales: &V, options: &V) -> R<V> {
        let requested = self.dtf_requested(locales)?;
        // `CoerceOptionsToObject`: `undefined` is no options, `null` cannot be an object.
        if matches!(options, V::Null) {
            return self.type_error("Intl.Collator.supportedLocalesOf called on null or undefined");
        }
        if !options.is_nullish() {
            let options = V::Obj(self.to_object(options)?);
            self.dtf_option(&options, "localeMatcher", &["lookup", "best fit"], SERVICE)?;
        }
        let mut found = Vec::new();
        for r in &requested {
            match best_available(&r.tag) {
                Ok(Some(_)) => found.push(V::str(&r.text())),
                Ok(None) => {}
                Err(e) => return self.collator_error(e),
            }
        }
        Ok(self.array(found))
    }

    /// `new Intl.Collator(locales, options)`, and the collator `localeCompare` makes.
    fn collator_resolve(&self, locales: &V, options: &V) -> R<Resolved> {
        let requested = self.dtf_requested(locales)?;
        let options = match options {
            V::Undef => {
                let o = O::new(Kind::Plain, None);
                o.0.borrow_mut().set_bare(true);
                V::Obj(o)
            }
            V::Null => return self.type_error("Cannot convert undefined or null to object"),
            other => V::Obj(self.to_object(other)?),
        };
        let usage = match self
            .dtf_option(&options, "usage", &["sort", "search"], SERVICE)?
            .as_deref()
        {
            Some("search") => 1,
            _ => 0,
        };
        self.dtf_option(&options, "localeMatcher", &["lookup", "best fit"], SERVICE)?;
        let collation = self.dtf_option(&options, "collation", &[], SERVICE)?;
        if let Some(c) = &collation {
            let ok = c
                .split('-')
                .all(|p| (3..=8).contains(&p.len()) && p.bytes().all(|b| b.is_ascii_alphanumeric()));
            if !ok {
                return self.range_error(&format!("Invalid collation : {c}"));
            }
        }
        let numeric = match self.get_str(&options, "numeric")? {
            V::Undef => None,
            v => Some(v.truthy()),
        };
        let case_first = self.dtf_option(&options, "caseFirst", &CASE_FIRSTS, SERVICE)?;
        let resolved = self.collator_locale(&requested, collation.as_deref(), usage == 1);
        let (locale, extensions, valid) = match resolved {
            Ok(r) => r,
            Err(e) => return self.collator_error(e),
        };
        let sensitivity = self.dtf_option(&options, "sensitivity", &SENSITIVITIES, SERVICE)?;
        let ignore_punctuation = match self.get_str(&options, "ignorePunctuation")? {
            V::Undef => None,
            v => Some(v.truthy()),
        };
        let numeric = numeric.or(extensions.kn);
        let case_first = match case_first {
            Some(c) => CASE_FIRSTS.iter().position(|v| *v == &*c),
            None => extensions
                .kf
                .as_deref()
                .and_then(|c| CASE_FIRSTS.iter().position(|v| *v == c)),
        };
        let sensitivity = match sensitivity {
            Some(s) => SENSITIVITIES.iter().position(|v| *v == &*s),
            None if usage == 0 => Some(3),
            None => None,
        };
        Ok(Resolved {
            locale,
            usage: valid.usage,
            collation: valid.collation,
            bundle: valid.bundle,
            kind: valid.kind,
            sensitivity,
            ignore_punctuation,
            numeric,
            case_first,
        })
    }

    /// `ResolveLocale` and the ICU collator it opens: the locale `resolvedOptions` shows, the ICU locale, the
    /// extension keywords it kept, and what the collator was loaded from.
    fn collator_locale(
        &self,
        requested: &[Requested],
        collation: Option<&str>,
        search: bool,
    ) -> Result<(String, Extensions, Valid), String> {
        let mut matched: Option<(&'static str, &Requested)> = None;
        for r in requested {
            let posix = (r.keyword("va").as_deref() == Some("posix")).then(|| format!("{}-u-va-posix", r.tag));
            let found = match posix.as_deref().map(best_available).transpose()?.flatten() {
                Some(f) => Some(f),
                None => best_available(&r.tag)?,
            };
            if let Some(found) = found {
                matched = Some((found, r));
                break;
            }
        }
        let (tag, request) = match matched {
            Some((t, r)) => (t, Some(r)),
            None => (
                best_available("en-US")?.ok_or("the default locale has no collation")?,
                None,
            ),
        };
        let id = id_of_tag(tag);
        let types = types_of(&id)?;
        let valid_type = |bcp: &str| {
            let legacy = legacy_type(bcp);
            legacy != "standard" && legacy != "search" && types.contains(&legacy)
        };
        // The extension keywords kept: those of the collator's keys with a value it has.
        let mut ext = Extensions::default();
        if let Some(r) = request {
            if let Some(co) = r.keyword("co").filter(|v| valid_type(v)) {
                ext.co = Some(co);
            }
            if let Some(kn) = r.keyword("kn") {
                ext.kn = kn_value(&kn);
            }
            if let Some(kf) = r.keyword("kf").filter(|v| CASE_FIRSTS.contains(&v.as_str())) {
                ext.kf = Some(kf);
            }
        }
        let mut keywords: Vec<(String, String)> = Vec::new();
        if let Some(co) = &ext.co {
            keywords.push(("co".into(), co.clone()));
        }
        if let Some(kf) = &ext.kf {
            keywords.push(("kf".into(), kf.clone()));
        }
        if let Some(kn) = ext.kn {
            keywords.push(("kn".into(), if kn { String::new() } else { "false".into() }));
        }
        let with_keywords = |base: &str, keywords: &[(String, String)]| -> String {
            let (base, posix) = match base.strip_suffix("-u-va-posix") {
                Some(b) => (b, true),
                None => (base, false),
            };
            let mut all: Vec<(String, String)> = keywords.to_vec();
            if posix {
                all.push(("va".into(), "posix".into()));
            }
            all.sort();
            let mut s = base.to_string();
            if !all.is_empty() {
                s.push_str("-u");
                for (k, v) in &all {
                    s.push('-');
                    s.push_str(k);
                    if !v.is_empty() {
                        s.push('-');
                        s.push_str(v);
                    }
                }
            }
            s
        };
        let r_locale = with_keywords(tag, &keywords);
        // The ICU locale the collator is opened with: the `co` the options ask for, or `search`.
        let mut co = ext.co.clone();
        if let Some(c) = collation {
            if co.as_deref().is_some_and(|e| e != c) {
                co = None;
            }
        }
        if search {
            co = Some("search".into());
        } else if let Some(c) = collation.map(str::to_ascii_lowercase) {
            if valid_type(&c) {
                co = Some(c);
            }
        }
        let loaded = coll::load(&id, co.as_deref().map(legacy_type).as_deref())?;
        // ICU's valid locale: the bundle opened, and the type when it is not the default one.
        let valid_type_name = (loaded.kind != loaded.default_kind).then(|| loaded.kind.clone());
        let same = ext.kn.is_none()
            && ext.kf.is_none()
            && loaded.valid == id
            && valid_type_name.as_deref() == co.as_deref().map(legacy_type).as_deref();
        let (usage, collation) = match valid_type_name.as_deref() {
            Some("search") => (1, "default".to_string()),
            Some(t) => (0, bcp_type(t).to_string()),
            None => (0, "default".to_string()),
        };
        let locale = if same {
            let shown: Vec<(String, String)> = match valid_type_name.as_deref() {
                Some("search") | None => Vec::new(),
                Some(t) => vec![("co".into(), bcp_type(t).to_string())],
            };
            with_keywords(&tag_of_id(&loaded.valid), &shown)
        } else {
            r_locale
        };
        Ok((
            locale,
            ext,
            Valid {
                usage,
                collation,
                bundle: loaded.bundle,
                kind: loaded.kind,
            },
        ))
    }

    /// `new Intl.Collator(locales, options)`, or `Intl.Collator(locales, options)`.
    pub fn construct_collator(&self, args: &[V]) -> R<V> {
        let a = |i: usize| args.get(i).cloned().unwrap_or(V::Undef);
        let r = self.collator_resolve(&a(0), &a(1))?;
        Ok(self.intl_object(SERVICE, "Intl.Collator.prototype", r.encode()))
    }

    fn collator_of(&self, this: &V, method: &str) -> R<Resolved> {
        let state = self.intl_state(this, SERVICE, method)?;
        match Resolved::decode(&state.state) {
            Some(r) => Ok(r),
            None => self.type_error("incompatible receiver"),
        }
    }

    fn collator_compare(&self, r: &Resolved, a: &str, b: &str) -> R<V> {
        let (t, s) = match r.settings() {
            Ok(Some(ts)) => ts,
            Ok(None) => return self.type_error("incompatible receiver"),
            Err(e) => return self.collator_error(e),
        };
        Ok(compare_with(t, &s, a, b))
    }

    /// `String.prototype.localeCompare(that, locales, options)`: as a collator made with them compares. The
    /// collator of a call with no options and at most one locale named is made once.
    pub fn locale_compare(&self, a: &str, b: &str, locales: &V, options: &V) -> R<V> {
        thread_local! {
            static MADE: RefCell<HashMap<String, (&'static Tailoring, Settings)>> = RefCell::new(HashMap::new());
        }
        let key = match (locales, options) {
            (V::Undef, V::Undef) => Some(String::new()),
            (V::Str(l), V::Undef) => Some(l.to_string()),
            _ => None,
        };
        if let Some(made) = key.as_ref().and_then(|k| MADE.with(|m| m.borrow().get(k).copied())) {
            return Ok(compare_with(made.0, &made.1, a, b));
        }
        let r = self.collator_resolve(locales, options)?;
        let (t, s) = match r.settings() {
            Ok(Some(ts)) => ts,
            Ok(None) => return self.type_error("incompatible receiver"),
            Err(e) => return self.collator_error(e),
        };
        if let Some(k) = key {
            MADE.with(|m| {
                let mut m = m.borrow_mut();
                // A few locales are what a page asks for; a page asking for many keeps only the latest.
                if m.len() >= 32 {
                    m.clear();
                }
                m.insert(k, (t, s));
            });
        }
        Ok(compare_with(t, &s, a, b))
    }

    /// The methods and getters of `Intl.Collator` instances.
    pub fn collator_method(&self, name: &str, this: &V, args: &[V]) -> R<V> {
        let a = |i: usize| args.get(i).cloned().unwrap_or(V::Undef);
        match name {
            "intl.col.compare.get" => {
                let state = self.intl_state(this, SERVICE, "compare")?;
                Ok(self.intl_bound_format(this, &state, "intl.col.compare"))
            }
            "intl.col.compare" => {
                let r = self.collator_of(this, "compare")?;
                let x: Str = self.to_str(&a(0))?;
                let y: Str = self.to_str(&a(1))?;
                self.collator_compare(&r, &x, &y)
            }
            "intl.col.resolvedOptions" => {
                let r = self.collator_of(this, "resolvedOptions")?;
                let (_, s) = match r.settings() {
                    Ok(Some(ts)) => ts,
                    Ok(None) => return self.type_error("incompatible receiver"),
                    Err(e) => return self.collator_error(e),
                };
                let o = O::new(Kind::Plain, self.native("Object.prototype").obj().cloned());
                o.set_own("locale", V::str(&r.locale));
                o.set_own("usage", V::str(if r.usage == 1 { "search" } else { "sort" }));
                let sensitivity = match s.strength() {
                    coll::PRIMARY if (s.options & coll::CASE_LEVEL) != 0 => "case",
                    coll::PRIMARY => "base",
                    coll::SECONDARY => "accent",
                    _ => "variant",
                };
                o.set_own("sensitivity", V::str(sensitivity));
                o.set_own(
                    "ignorePunctuation",
                    V::Bool((s.options & coll::ALTERNATE_MASK) == coll::SHIFTED),
                );
                o.set_own("collation", V::str(&r.collation));
                o.set_own("numeric", V::Bool((s.options & coll::NUMERIC) != 0));
                o.set_own(
                    "caseFirst",
                    V::str(match s.case_first() {
                        1 => "lower",
                        2 => "upper",
                        _ => "false",
                    }),
                );
                Ok(V::Obj(o))
            }
            _ => self.unsupported(format!("Intl.Collator.prototype.{name}")),
        }
    }
}

/// Two strings compared, as -1, 0 or 1.
fn compare_with(t: &Tailoring, s: &Settings, a: &str, b: &str) -> V {
    let order = if a == b {
        Ordering::Equal
    } else {
        coll::compare(t, s, &coll::collation_text(a), &coll::collation_text(b))
    };
    V::Num(match order {
        Ordering::Less => -1.0,
        Ordering::Equal => 0.0,
        Ordering::Greater => 1.0,
    })
}

/// The extension keywords of the request a collator kept.
#[derive(Default)]
struct Extensions {
    co: Option<String>,
    kn: Option<bool>,
    kf: Option<String>,
}

/// What ICU loaded: the usage and collation its valid locale shows, and the tailoring's bundle and type.
struct Valid {
    usage: usize,
    collation: String,
    bundle: String,
    kind: String,
}
