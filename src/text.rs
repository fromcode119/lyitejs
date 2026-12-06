//! String helpers with JavaScript's semantics, for templates that must print exactly what a component
//! computed with `String.prototype.split` / `replace`, and a per-render `once` for output a component
//! library writes only the first time (a style rule emitted once per page).

use minijinja::{Error, ErrorKind};
use regex::Regex;
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::sync::{Mutex, OnceLock};

thread_local! {
    static SEEN: RefCell<HashSet<String>> = RefCell::new(HashSet::new());
}

/// Forgets what `once` has seen: called at the start of every render.
pub fn begin_render() {
    SEEN.with(|seen| seen.borrow_mut().clear());
}

/// True the first time `key` is asked for in this render, false after.
pub fn once(key: String) -> bool {
    SEEN.with(|seen| seen.borrow_mut().insert(key))
}

/// Compiled patterns, kept: templates ask for the same few patterns on every render.
fn pattern(source: &str) -> Result<Regex, Error> {
    static CACHE: OnceLock<Mutex<HashMap<String, Regex>>> = OnceLock::new();
    let cache = CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    if let Some(found) = cache.lock().ok().and_then(|map| map.get(source).cloned()) {
        return Ok(found);
    }
    let compiled = Regex::new(source)
        .map_err(|error| Error::new(ErrorKind::InvalidOperation, format!("bad pattern {source:?}: {error}")))?;
    if let Ok(mut map) = cache.lock() {
        if map.len() < 256 {
            map.insert(source.to_string(), compiled.clone());
        }
    }
    Ok(compiled)
}

/// `text.split(/pattern/)`: the pieces between matches, with every capture group's text placed between
/// them as JavaScript does (an unmatched group gives an empty piece, where JavaScript gives `undefined`).
pub fn js_split(text: &str, source: &str) -> Result<Vec<String>, Error> {
    let regex = pattern(source)?;
    let mut parts = Vec::new();
    let mut last = 0;
    for captures in regex.captures_iter(text) {
        let whole = captures.get(0).expect("match");
        // JavaScript skips an empty match at the position where the previous piece ended.
        // and an empty match at the very end of the text.
        if whole.start() == whole.end() && (whole.start() == last || whole.start() == text.len()) {
            continue;
        }
        parts.push(text[last..whole.start()].to_string());
        for group in captures.iter().skip(1) {
            parts.push(group.map(|g| g.as_str().to_string()).unwrap_or_default());
        }
        last = whole.end();
    }
    parts.push(text[last..].to_string());
    Ok(parts)
}

/// `text.replace(/pattern/g, replacement)`, with `$1` / `$<name>` / `$&` in the replacement.
pub fn js_replace(text: &str, source: &str, replacement: &str) -> Result<String, Error> {
    let regex = pattern(source)?;
    let template = js_replacement(replacement);
    Ok(regex.replace_all(text, template.as_str()).into_owned())
}

/// A JavaScript replacement string in the regex crate's syntax: `$1` → `${1}` (so `$1a` stays group 1
/// followed by `a`), `$<name>` → `${name}`, `$&` → `${0}`, `$$` → `$$`; any other `$` is literal.
fn js_replacement(replacement: &str) -> String {
    let chars: Vec<char> = replacement.chars().collect();
    let mut out = String::with_capacity(replacement.len() + 8);
    let mut i = 0;
    while i < chars.len() {
        if chars[i] != '$' || i + 1 == chars.len() {
            out.push(chars[i]);
            i += 1;
            continue;
        }
        let next = chars[i + 1];
        if next == '$' {
            out.push_str("$$");
            i += 2;
        } else if next == '&' {
            out.push_str("${0}");
            i += 2;
        } else if next.is_ascii_digit() {
            let mut end = i + 1;
            while end < chars.len() && end < i + 3 && chars[end].is_ascii_digit() {
                end += 1;
            }
            out.push_str(&format!("${{{}}}", chars[i + 1..end].iter().collect::<String>()));
            i = end;
        } else if next == '<' {
            match chars[i + 2..].iter().position(|&c| c == '>') {
                Some(len) => {
                    out.push_str(&format!(
                        "${{{}}}",
                        chars[i + 2..i + 2 + len].iter().collect::<String>()
                    ));
                    i += 3 + len;
                }
                None => {
                    out.push_str("$$");
                    i += 1;
                }
            }
        } else {
            out.push_str("$$");
            i += 1;
        }
    }
    out
}
