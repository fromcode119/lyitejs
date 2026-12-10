//! `URL` and `URLSearchParams` as the WHATWG URL standard defines them, for the URLs a page builds: absolute
//! and relative http(s) URLs, opaque ones (`mailto:`, `data:`), path dot-segments, percent-encoding and
//! form-encoded query strings. Hosts are taken as written, lower-cased (no international domain names).

use crate::logic::jstr::Str;

use super::interp::{Ctl, Interp, R};
use super::value::{Kind, Slot, O, V};

#[derive(Clone, Default)]
struct Parts {
    scheme: String,
    username: String,
    password: String,
    host: Option<String>,
    port: String,
    path: String,
    query: Option<String>,
    fragment: Option<String>,
    opaque: bool,
}

const SPECIAL: &[(&str, &str)] = &[
    ("http", "80"),
    ("https", "443"),
    ("ws", "80"),
    ("wss", "443"),
    ("ftp", "21"),
    ("file", ""),
];

fn is_special(scheme: &str) -> bool {
    SPECIAL.iter().any(|(s, _)| *s == scheme)
}

fn encode(s: &str, keep: impl Fn(u8) -> bool) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if !(0x21..0x80).contains(&b) || b == 0x7f || !keep(b) {
            out.push_str(&format!("%{b:02X}"));
        } else {
            out.push(b as char);
        }
    }
    out
}
fn path_keep(b: u8) -> bool {
    !matches!(b, b'"' | b'#' | b'<' | b'>' | b'?' | b'`' | b'{' | b'}')
}
fn query_keep(special: bool) -> impl Fn(u8) -> bool {
    move |b| !(matches!(b, b'"' | b'#' | b'<' | b'>') || special && b == b'\'')
}
fn fragment_keep(b: u8) -> bool {
    !matches!(b, b'"' | b'<' | b'>' | b'`')
}
fn userinfo_keep(b: u8) -> bool {
    path_keep(b) && !matches!(b, b'/' | b':' | b';' | b'=' | b'@' | b'[' | b'\\' | b']' | b'^' | b'|')
}

impl Parts {
    fn special(&self) -> bool {
        is_special(&self.scheme)
    }
    fn host_text(&self) -> String {
        let h = self.host.clone().unwrap_or_default();
        if self.port.is_empty() {
            h
        } else {
            format!("{h}:{}", self.port)
        }
    }
    fn href(&self) -> String {
        let mut s = format!("{}:", self.scheme);
        if self.host.is_some() {
            s.push_str("//");
            if !self.username.is_empty() || !self.password.is_empty() {
                s.push_str(&self.username);
                if !self.password.is_empty() {
                    s.push(':');
                    s.push_str(&self.password);
                }
                s.push('@');
            }
            s.push_str(&self.host_text());
        }
        s.push_str(&self.path);
        if let Some(q) = &self.query {
            s.push('?');
            s.push_str(q);
        }
        if let Some(f) = &self.fragment {
            s.push('#');
            s.push_str(f);
        }
        s
    }
    fn origin(&self) -> String {
        if self.special() && self.scheme != "file" {
            format!("{}://{}", self.scheme, self.host_text())
        } else {
            "null".into()
        }
    }
}

fn normalize_path(path: &str, special: bool) -> String {
    let path = if special {
        path.replace('\\', "/")
    } else {
        path.to_string()
    };
    let mut out: Vec<String> = Vec::new();
    let segments: Vec<&str> = path.split('/').skip(1).collect();
    let n = segments.len();
    for (i, seg) in segments.iter().enumerate() {
        let lower = seg.to_ascii_lowercase();
        let last = i + 1 == n;
        match lower.as_str() {
            "." | "%2e" => {
                if last {
                    out.push(String::new());
                }
            }
            ".." | ".%2e" | "%2e." | "%2e%2e" => {
                out.pop();
                if last {
                    out.push(String::new());
                }
            }
            _ => out.push(encode(seg, path_keep)),
        }
    }
    format!("/{}", out.join("/"))
}

fn parse_authority(auth: &str, scheme: &str) -> Option<(String, String, String, String)> {
    let (userinfo, hostport) = match auth.rfind('@') {
        Some(i) => (&auth[..i], &auth[i + 1..]),
        None => ("", auth),
    };
    let (user, pass) = match userinfo.split_once(':') {
        Some((u, p)) => (u, p),
        None => (userinfo, ""),
    };
    let (host, port) = if hostport.starts_with('[') {
        let end = hostport.find(']')?;
        (&hostport[..=end], hostport[end + 1..].strip_prefix(':').unwrap_or(""))
    } else {
        match hostport.rsplit_once(':') {
            Some((h, p)) => (h, p),
            None => (hostport, ""),
        }
    };
    if !port.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    let port = if port.is_empty() {
        String::new()
    } else {
        let n: u32 = port.parse().ok()?;
        if n > 65535 {
            return None;
        }
        let n = n.to_string();
        if SPECIAL.iter().any(|(s, d)| *s == scheme && *d == n) {
            String::new()
        } else {
            n
        }
    };
    let host = host.to_ascii_lowercase();
    if host.is_empty() && scheme != "file" && is_special(scheme) {
        return None;
    }
    if host.chars().any(|c| {
        matches!(
            c,
            ' ' | '#' | '%' | '/' | ':' | '<' | '>' | '?' | '@' | '\\' | '^' | '|'
        ) && !host.starts_with('[')
    }) {
        return None;
    }
    Some((encode(user, userinfo_keep), encode(pass, userinfo_keep), host, port))
}

/// Splits `rest` into path, query and fragment and stores them, encoded.
fn finish(mut p: Parts, rest: &str) -> Parts {
    let (before_frag, frag) = match rest.find('#') {
        Some(i) => (&rest[..i], Some(&rest[i + 1..])),
        None => (rest, None),
    };
    let (path, query) = match before_frag.find('?') {
        Some(i) => (&before_frag[..i], Some(&before_frag[i + 1..])),
        None => (before_frag, None),
    };
    let special = p.special();
    p.path = if p.opaque {
        path.bytes()
            .map(|b| {
                if !(0x20..0x7f).contains(&b) {
                    format!("%{b:02X}")
                } else {
                    (b as char).to_string()
                }
            })
            .collect()
    } else if path.is_empty() {
        if special {
            "/".into()
        } else {
            String::new()
        }
    } else {
        let path = if path.starts_with('/') || (special && path.starts_with('\\')) {
            path.to_string()
        } else {
            format!("/{path}")
        };
        normalize_path(&path, special)
    };
    p.query = query.map(|q| encode(q, query_keep(special)));
    p.fragment = frag.map(|f| encode(f, fragment_keep));
    p
}

fn parse(input: &str, base: Option<&Parts>) -> Option<Parts> {
    let trimmed = input.trim_matches(|c: char| (c as u32) <= 0x20);
    let clean: String = trimmed.chars().filter(|c| !matches!(c, '\t' | '\n' | '\r')).collect();
    let s = clean.as_str();
    let scheme_end = s.find(':').filter(|&i| {
        let sch = &s[..i];
        !sch.is_empty()
            && sch.chars().next().unwrap().is_ascii_alphabetic()
            && sch
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'))
    });
    if let Some(i) = scheme_end {
        let scheme = s[..i].to_ascii_lowercase();
        let rest = &s[i + 1..];
        if is_special(&scheme) {
            if let Some(b) = base.filter(|b| b.scheme == scheme && !rest.starts_with('/') && !rest.starts_with('\\')) {
                return relative(rest, b);
            }
            // `file:` takes exactly two slashes before its host, which is usually empty: `file:///a/b` is the path
            // `/a/b` on no host. Other special schemes skip any number of slashes.
            if scheme == "file" {
                let (host, path) = match rest.strip_prefix("//").or_else(|| rest.strip_prefix("\\\\")) {
                    Some(after) => {
                        let end = after.find(['/', '\\', '?', '#']).unwrap_or(after.len());
                        (after[..end].to_ascii_lowercase(), &after[end..])
                    }
                    None => (String::new(), rest),
                };
                let path = if path.starts_with(['/', '\\', '?', '#']) || path.is_empty() {
                    path.to_string()
                } else {
                    format!("/{path}")
                };
                let p = Parts {
                    scheme,
                    host: Some(if host == "localhost" { String::new() } else { host }),
                    ..Default::default()
                };
                return Some(finish(p, &path));
            }
            let rest = rest.trim_start_matches(['/', '\\']);
            let end = rest.find(['/', '\\', '?', '#']).unwrap_or(rest.len());
            let (username, password, host, port) = parse_authority(&rest[..end], &scheme)?;
            let p = Parts {
                scheme,
                username,
                password,
                host: Some(host),
                port,
                ..Default::default()
            };
            return Some(finish(p, &rest[end..]));
        }
        if let Some(after) = rest.strip_prefix("//") {
            let end = after.find(['/', '?', '#']).unwrap_or(after.len());
            let (username, password, host, port) = parse_authority(&after[..end], &scheme)?;
            let p = Parts {
                scheme,
                username,
                password,
                host: Some(host),
                port,
                ..Default::default()
            };
            return Some(finish(p, &after[end..]));
        }
        let opaque = !rest.starts_with('/');
        let p = Parts {
            scheme,
            opaque,
            ..Default::default()
        };
        return Some(finish(p, rest));
    }
    relative(s, base?)
}

fn relative(s: &str, base: &Parts) -> Option<Parts> {
    if base.opaque {
        return s.strip_prefix('#').map(|f| Parts {
            fragment: Some(encode(f, fragment_keep)),
            ..base.clone()
        });
    }
    let special = base.special();
    let slash = |c: char| c == '/' || (special && c == '\\');
    let mut chars = s.chars();
    match (chars.next(), chars.next()) {
        (Some(a), Some(b)) if slash(a) && slash(b) => {
            let after = &s[2..];
            let end = after
                .find(|c: char| slash(c) || c == '?' || c == '#')
                .unwrap_or(after.len());
            let (username, password, host, port) = parse_authority(&after[..end], &base.scheme)?;
            let p = Parts {
                scheme: base.scheme.clone(),
                username,
                password,
                host: Some(host),
                port,
                ..Default::default()
            };
            Some(finish(p, &after[end..]))
        }
        (Some(a), _) if slash(a) => Some(finish(
            Parts {
                path: String::new(),
                query: None,
                fragment: None,
                ..base.clone()
            },
            s,
        )),
        (Some('?'), _) => {
            let mut p = finish(
                Parts {
                    query: None,
                    fragment: None,
                    ..base.clone()
                },
                &format!("/{s}"),
            );
            p.path = base.path.clone();
            Some(p)
        }
        (Some('#'), _) => Some(Parts {
            fragment: Some(encode(&s[1..], fragment_keep)),
            ..base.clone()
        }),
        (None, _) => Some(Parts {
            fragment: None,
            ..base.clone()
        }),
        _ => {
            let dir = match base.path.rfind('/') {
                Some(i) => &base.path[..=i],
                None => "/",
            };
            Some(finish(
                Parts {
                    query: None,
                    fragment: None,
                    ..base.clone()
                },
                &format!("{dir}{s}"),
            ))
        }
    }
}

fn form_encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        match b {
            b' ' => out.push('+'),
            b'*' | b'-' | b'.' | b'_' => out.push(b as char),
            b if b.is_ascii_alphanumeric() => out.push(b as char),
            b => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

pub(crate) fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            if let Some(b) = super::builtins::hex_byte(bytes, i + 1) {
                out.push(b);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn form_parse(q: &str) -> Vec<(String, String)> {
    q.split('&')
        .filter(|p| !p.is_empty())
        .map(|p| {
            let (k, v) = p.split_once('=').unwrap_or((p, ""));
            (
                percent_decode(&k.replace('+', " ")),
                percent_decode(&v.replace('+', " ")),
            )
        })
        .collect()
}

const URL_GETTERS: &[&str] = &[
    "href",
    "origin",
    "protocol",
    "username",
    "password",
    "host",
    "hostname",
    "port",
    "pathname",
    "search",
    "hash",
    "searchParams",
];

impl<'p> Interp<'p> {
    fn url_proto(&self) -> O {
        self.cached_proto("URL.prototype", |p| {
            for g in URL_GETTERS {
                let get = self.native(url_name("url.get.", g));
                let set = if matches!(*g, "origin" | "searchParams") {
                    None
                } else {
                    Some(self.native(url_name("url.set.", g)))
                };
                p.0.borrow_mut()
                    .props
                    .insert(Str::from(*g), Slot::accessor(Some(get), set));
            }
            p.set_own("toString", self.native("url.get.href"));
            p.set_own("toJSON", self.native("url.get.href"));
        })
    }

    fn params_proto(&self) -> O {
        self.cached_proto("URLSearchParams.prototype", |p| {
            for m in [
                "get", "getAll", "set", "append", "has", "delete", "toString", "forEach", "entries", "keys", "values",
                "sort",
            ] {
                p.set_own(m, self.native(url_name("usp.", m)));
            }
            p.set_own("@@Symbol.iterator", self.native("usp.entries"));
            p.0.borrow_mut()
                .props
                .insert(Str::from("size"), Slot::accessor(Some(self.native("usp.size")), None));
        })
    }

    fn parts_of(&self, url: &V) -> R<Parts> {
        let Some(o) = url.obj() else {
            return self.type_error("not a URL");
        };
        let text = match o.own("@@href") {
            Some(Slot::Data(V::Str(s))) => s,
            _ => return self.type_error("not a URL"),
        };
        Ok(parse(&text, None).unwrap_or_default())
    }

    fn store_parts(&self, url: &V, p: &Parts) {
        if let Some(o) = url.obj() {
            o.set_own("@@href", V::Str(Str::from(p.href())));
            if let Some(Slot::Data(params)) = o.own("@@params") {
                if let Some(po) = params.obj() {
                    let list = p.query.as_deref().map(form_parse).unwrap_or_default();
                    po.set_own("@@list", self.pairs(list));
                }
            }
        }
    }

    fn pairs(&self, list: Vec<(String, String)>) -> V {
        self.array(
            list.into_iter()
                .map(|(k, v)| self.array(vec![V::str(&k), V::str(&v)]))
                .collect(),
        )
    }

    fn list_of(&self, params: &V) -> R<Vec<(String, String)>> {
        let list = match params.obj().and_then(|o| o.own("@@list")) {
            Some(Slot::Data(v)) => v,
            _ => return self.type_error("not URLSearchParams"),
        };
        let mut out = Vec::new();
        for pair in self.iterate(&list)? {
            out.push((
                self.to_str(&self.get_str(&pair, "0")?)?.to_string(),
                self.to_str(&self.get_str(&pair, "1")?)?.to_string(),
            ));
        }
        Ok(out)
    }

    /// Writes a changed list back, and into the URL it belongs to.
    fn store_list(&self, params: &V, list: Vec<(String, String)>) -> R<()> {
        let Some(o) = params.obj() else { return Ok(()) };
        let text = list
            .iter()
            .map(|(k, v)| format!("{}={}", form_encode(k), form_encode(v)))
            .collect::<Vec<_>>()
            .join("&");
        o.set_own("@@list", self.pairs(list));
        if let Some(Slot::Data(owner)) = o.own("@@owner") {
            let mut p = self.parts_of(&owner)?;
            p.query = if text.is_empty() { None } else { Some(text) };
            if let Some(oo) = owner.obj() {
                oo.set_own("@@href", V::Str(Str::from(p.href())));
            }
        }
        Ok(())
    }

    pub fn construct_url(&self, n: &str, args: &[V]) -> R<V> {
        let a = |i: usize| args.get(i).cloned().unwrap_or(V::Undef);
        if n == "URLSearchParams" {
            let init = a(0);
            let list = match &init {
                V::Undef | V::Null => vec![],
                V::Obj(o) if o.own("@@list").is_some() => self.list_of(&init)?,
                V::Obj(o) if o.is_array() || self.has(&init, "@@Symbol.iterator") => {
                    let mut l = Vec::new();
                    for pair in self.iterate(&init)? {
                        l.push((
                            self.to_str(&self.get_str(&pair, "0")?)?.to_string(),
                            self.to_str(&self.get_str(&pair, "1")?)?.to_string(),
                        ));
                    }
                    let _ = o;
                    l
                }
                V::Obj(o) => {
                    let mut l = Vec::new();
                    for k in o.keys().into_iter().filter(|k| !k.starts_with("@@")) {
                        l.push((k.to_string(), self.to_str(&self.get_str(&init, &k)?)?.to_string()));
                    }
                    l
                }
                other => {
                    let s = self.to_str(other)?;
                    form_parse(s.strip_prefix('?').unwrap_or(&s))
                }
            };
            let o = O::new(Kind::Plain, Some(self.params_proto()));
            o.set_own("@@list", self.pairs(list));
            return Ok(V::Obj(o));
        }
        let input = self.to_str(&a(0))?;
        let base = match a(1) {
            V::Undef => None,
            b => {
                let text = self.to_str(&b)?;
                match parse(&text, None) {
                    Some(p) => Some(p),
                    None => return Err(Ctl::Throw(self.error("TypeError", "Invalid base URL"))),
                }
            }
        };
        let Some(parts) = parse(&input, base.as_ref()) else {
            return Err(Ctl::Throw(self.error("TypeError", "Invalid URL")));
        };
        let o = O::new(Kind::Plain, Some(self.url_proto()));
        let url = V::Obj(o.clone());
        o.set_own("@@href", V::Str(Str::from(parts.href())));
        let params = O::new(Kind::Plain, Some(self.params_proto()));
        params.set_own(
            "@@list",
            self.pairs(parts.query.as_deref().map(form_parse).unwrap_or_default()),
        );
        params.set_own("@@owner", url.clone());
        o.set_own("@@params", V::Obj(params));
        Ok(url)
    }

    pub fn url_can_parse(&self, args: &[V]) -> R<V> {
        let input = self.to_str(&args.first().cloned().unwrap_or(V::Undef))?;
        let base = match args.get(1) {
            None | Some(V::Undef) => None,
            Some(b) => match parse(&self.to_str(b)?, None) {
                Some(p) => Some(p),
                None => return Ok(V::Bool(false)),
            },
        };
        Ok(V::Bool(parse(&input, base.as_ref()).is_some()))
    }

    pub fn url_method(&self, name: &str, this: &V, args: &[V]) -> R<V> {
        let a = |i: usize| args.get(i).cloned().unwrap_or(V::Undef);
        if let Some(field) = name.strip_prefix("url.get.") {
            if field == "searchParams" {
                return Ok(match this.obj().and_then(|o| o.own("@@params")) {
                    Some(Slot::Data(v)) => v,
                    _ => V::Undef,
                });
            }
            let p = self.parts_of(this)?;
            let text = match field {
                "href" => p.href(),
                "origin" => p.origin(),
                "protocol" => format!("{}:", p.scheme),
                "username" => p.username.clone(),
                "password" => p.password.clone(),
                "host" => p.host_text(),
                "hostname" => p.host.clone().unwrap_or_default(),
                "port" => p.port.clone(),
                "pathname" => p.path.clone(),
                "search" => p
                    .query
                    .as_deref()
                    .filter(|q| !q.is_empty())
                    .map(|q| format!("?{q}"))
                    .unwrap_or_default(),
                "hash" => p
                    .fragment
                    .as_deref()
                    .filter(|f| !f.is_empty())
                    .map(|f| format!("#{f}"))
                    .unwrap_or_default(),
                _ => return self.unsupported(name),
            };
            return Ok(V::Str(Str::from(text)));
        }
        if let Some(field) = name.strip_prefix("url.set.") {
            let value = self.to_str(&a(0))?.to_string();
            let mut p = self.parts_of(this)?;
            match field {
                "href" => match parse(&value, None) {
                    Some(n) => p = n,
                    None => return Err(Ctl::Throw(self.error("TypeError", "Invalid URL"))),
                },
                "search" => {
                    let q = value.strip_prefix('?').unwrap_or(&value);
                    p.query = if q.is_empty() {
                        None
                    } else {
                        Some(encode(q, query_keep(p.special())))
                    };
                }
                "hash" => {
                    let f = value.strip_prefix('#').unwrap_or(&value);
                    p.fragment = if f.is_empty() {
                        None
                    } else {
                        Some(encode(f, fragment_keep))
                    };
                }
                "pathname" if !p.opaque => {
                    let path = if value.starts_with('/') {
                        value
                    } else {
                        format!("/{value}")
                    };
                    p.path = normalize_path(&path, p.special());
                }
                "hostname" | "host" => {
                    if let Some((_, _, h, port)) = parse_authority(&value, &p.scheme) {
                        p.host = Some(h);
                        if field == "host" {
                            p.port = port;
                        }
                    }
                }
                "port" => {
                    let digits: String = value.chars().take_while(|c| c.is_ascii_digit()).collect();
                    p.port = if SPECIAL.iter().any(|(s, d)| *s == p.scheme && *d == digits) {
                        String::new()
                    } else {
                        digits
                    };
                }
                "protocol" => {
                    let s = value.trim_end_matches(':').to_ascii_lowercase();
                    if is_special(&s) == p.special() {
                        p.scheme = s;
                    }
                }
                "username" => p.username = encode(&value, userinfo_keep),
                "password" => p.password = encode(&value, userinfo_keep),
                _ => {}
            }
            self.store_parts(this, &p);
            return Ok(V::Undef);
        }
        let mut list = self.list_of(this)?;
        Ok(match name {
            "usp.size" => V::Num(list.len() as f64),
            "usp.get" => {
                let k = self.to_str(&a(0))?;
                list.iter()
                    .find(|(x, _)| **x == *k)
                    .map(|(_, v)| V::str(v))
                    .unwrap_or(V::Null)
            }
            "usp.getAll" => {
                let k = self.to_str(&a(0))?;
                self.array(list.iter().filter(|(x, _)| **x == *k).map(|(_, v)| V::str(v)).collect())
            }
            "usp.has" => {
                let k = self.to_str(&a(0))?;
                V::Bool(list.iter().any(|(x, _)| **x == *k))
            }
            "usp.append" => {
                list.push((self.to_str(&a(0))?.to_string(), self.to_str(&a(1))?.to_string()));
                self.store_list(this, list)?;
                V::Undef
            }
            "usp.set" => {
                let k = self.to_str(&a(0))?.to_string();
                let v = self.to_str(&a(1))?.to_string();
                match list.iter().position(|(x, _)| *x == k) {
                    Some(i) => {
                        list[i].1 = v;
                        let mut seen = false;
                        list.retain(|(x, _)| {
                            if *x != k {
                                return true;
                            }
                            let keep = !seen;
                            seen = true;
                            keep
                        });
                    }
                    None => list.push((k, v)),
                }
                self.store_list(this, list)?;
                V::Undef
            }
            "usp.delete" => {
                let k = self.to_str(&a(0))?.to_string();
                list.retain(|(x, _)| *x != k);
                self.store_list(this, list)?;
                V::Undef
            }
            "usp.sort" => {
                list.sort_by(|x, y| super::interp::utf16_cmp(&x.0, &y.0));
                self.store_list(this, list)?;
                V::Undef
            }
            "usp.toString" => V::Str(Str::from(
                list.iter()
                    .map(|(k, v)| format!("{}={}", form_encode(k), form_encode(v)))
                    .collect::<Vec<_>>()
                    .join("&"),
            )),
            "usp.forEach" => {
                for (k, v) in list {
                    self.call(&a(0), a(1), vec![V::str(&v), V::str(&k), this.clone()])?;
                }
                V::Undef
            }
            "usp.entries" => self.pairs(list),
            "usp.keys" => self.array(list.into_iter().map(|(k, _)| V::str(&k)).collect()),
            "usp.values" => self.array(list.into_iter().map(|(_, v)| V::str(&v)).collect()),
            _ => return self.unsupported(name),
        })
    }
}

fn url_name(prefix: &str, field: &str) -> &'static str {
    const NAMES: &[&str] = &[
        "url.get.href",
        "url.get.origin",
        "url.get.protocol",
        "url.get.username",
        "url.get.password",
        "url.get.host",
        "url.get.hostname",
        "url.get.port",
        "url.get.pathname",
        "url.get.search",
        "url.get.hash",
        "url.get.searchParams",
        "url.set.href",
        "url.set.protocol",
        "url.set.username",
        "url.set.password",
        "url.set.host",
        "url.set.hostname",
        "url.set.port",
        "url.set.pathname",
        "url.set.search",
        "url.set.hash",
        "usp.get",
        "usp.getAll",
        "usp.set",
        "usp.append",
        "usp.has",
        "usp.delete",
        "usp.toString",
        "usp.forEach",
        "usp.entries",
        "usp.keys",
        "usp.values",
        "usp.sort",
        "usp.size",
    ];
    let full = format!("{prefix}{field}");
    NAMES.iter().copied().find(|n| *n == full).expect("known URL member")
}
