//! A JavaScript regular expression behind one interface, run by one of two engines.
//!
//! A pattern the linear-time engine can run runs there, so no pattern — one built from data included — can take
//! exponential time. What only a backtracking engine can do (lookahead, lookbehind, back-references) runs on an
//! ECMAScript engine with JavaScript's own semantics; such patterns are written in an application's code.

pub enum Engine {
    Linear(regex::Regex),
    Full(regress::Regex),
}

pub struct Re {
    engine: Engine,
    /// Named groups, in the order they appear in the pattern.
    names: Vec<String>,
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
    named: Vec<(String, Option<(usize, usize)>)>,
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
    pub fn name(&self, n: &str) -> Option<M<'h>> {
        self.named.iter().find(|(k, _)| k == n).and_then(|(_, s)| self.span(*s))
    }
}

impl Re {
    pub fn linear(r: regex::Regex) -> Re {
        let names = r.capture_names().flatten().map(String::from).collect();
        Re {
            engine: Engine::Linear(r),
            names,
        }
    }

    /// The ECMAScript engine, for a pattern the linear engine cannot express.
    pub fn full(src: &str, flags: &str) -> Result<Re, String> {
        let own: String = flags
            .chars()
            .filter(|c| matches!(c, 'i' | 'm' | 's' | 'u' | 'v'))
            .collect();
        let r = regress::Regex::with_flags(src, own.as_str()).map_err(|e| e.to_string())?;
        Ok(Re {
            engine: Engine::Full(r),
            names: group_names(src),
        })
    }

    /// Whether this pattern runs on the backtracking engine (it was written in the program's code).
    pub fn is_full(&self) -> bool {
        matches!(self.engine, Engine::Full(_))
    }

    pub fn capture_names(&self) -> impl Iterator<Item = &str> {
        self.names.iter().map(String::as_str)
    }

    pub fn captures_at<'h>(&self, hay: &'h str, start: usize) -> Option<Caps<'h>> {
        match &self.engine {
            // Without groups, only where the match is is wanted: the DFA finds that without the capturing engine.
            Engine::Linear(r) if r.captures_len() == 1 => r.find_at(hay, start).map(|m| Caps {
                hay,
                spans: smallvec::smallvec![Some((m.start(), m.end()))],
                named: Vec::new(),
            }),
            Engine::Linear(r) => r.captures_at(hay, start).map(|c| Caps {
                hay,
                spans: c.iter().map(|g| g.map(|g| (g.start(), g.end()))).collect(),
                named: self
                    .names
                    .iter()
                    .map(|n| (n.clone(), c.name(n).map(|g| (g.start(), g.end()))))
                    .collect(),
            }),
            Engine::Full(r) => {
                if start > hay.len() {
                    return None;
                }
                r.find_from(hay, start).next().map(|m| Caps {
                    hay,
                    spans: m.groups().map(|g| g.map(|g| (g.start, g.end))).collect(),
                    named: self
                        .names
                        .iter()
                        .map(|n| (n.clone(), m.named_group(n).map(|g| (g.start, g.end))))
                        .collect(),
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
        let (start, end) = match &self.engine {
            Engine::Linear(r) => r.find_at(hay, start).map(|m| (m.start(), m.end()))?,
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
        match &self.engine {
            Engine::Linear(r) => r.is_match_at(hay, start),
            Engine::Full(r) => start <= hay.len() && r.find_from(hay, start).next().is_some(),
        }
    }
}

/// The names of `(?<name>…)` groups, in order; lookbehinds `(?<=` and `(?<!` are not groups.
fn group_names(src: &str) -> Vec<String> {
    let chars: Vec<char> = src.chars().collect();
    let mut names = Vec::new();
    let mut i = 0;
    let mut in_class = false;
    while i < chars.len() {
        match chars[i] {
            '\\' => i += 1,
            '[' => in_class = true,
            ']' => in_class = false,
            '(' if !in_class
                && chars.get(i + 1) == Some(&'?')
                && chars.get(i + 2) == Some(&'<')
                && !matches!(chars.get(i + 3), Some('=' | '!')) =>
            {
                let end = chars[i + 3..].iter().position(|&c| c == '>').map(|p| p + i + 3);
                if let Some(end) = end {
                    names.push(chars[i + 3..end].iter().collect());
                    i = end;
                }
            }
            _ => {}
        }
        i += 1;
    }
    names
}
