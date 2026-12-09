//! What a translated program's `fetch` does on a server: plain HTTP to the places the person running the server
//! named, within a time limit. Nothing is reachable by default: a server that is not told where its program may
//! fetch from answers every `fetch` with an error that says which flag to set.

use std::io::{Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

/// Where a program may fetch from, and for how long.
#[derive(Clone, Debug, Default)]
pub struct Policy {
    /// What a relative URL (`/api/posts`) is resolved against, and a place `fetch` may always reach.
    pub base: Option<String>,
    /// More places, each `host` (any port) or `host:port`.
    pub allow: Vec<String>,
    /// The whole of one fetch, redirects included.
    pub timeout: Duration,
    /// The largest answer body read, in bytes.
    pub max_body: usize,
}

static POLICY: OnceLock<Policy> = OnceLock::new();

/// Sets the policy of this process, once; a later call is ignored.
pub fn set_policy(policy: Policy) {
    let _ = POLICY.set(policy);
}

pub fn policy() -> Option<&'static Policy> {
    POLICY.get()
}

/// An `http://` URL taken apart.
#[derive(Clone, Debug, PartialEq)]
pub struct Url {
    pub host: String,
    pub port: u16,
    /// Path and query, starting with `/`.
    pub target: String,
}

impl Url {
    pub fn parse(text: &str) -> Result<Url, String> {
        let rest = match text.split_once("://") {
            Some(("http", rest)) => rest,
            Some(("https", _)) => {
                return Err(format!(
                    "{text}: https is not available to a program's fetch; reach the API over http (for example through a local proxy)"
                ))
            }
            _ => return Err(format!("{text}: not an http URL")),
        };
        let (authority, target) = match rest.find(['/', '?', '#']) {
            Some(at) => (&rest[..at], &rest[at..]),
            None => (rest, "/"),
        };
        let target = target.split('#').next().unwrap_or("/");
        let target = if target.starts_with('/') {
            target.to_string()
        } else {
            format!("/{target}")
        };
        let authority = authority.rsplit('@').next().unwrap_or(authority);
        let (host, port) = match authority.rsplit_once(':') {
            Some((host, port)) if !port.is_empty() && port.chars().all(|c| c.is_ascii_digit()) => {
                (host, port.parse::<u16>().map_err(|_| format!("{text}: bad port"))?)
            }
            _ => (authority, 80),
        };
        if host.is_empty() {
            return Err(format!("{text}: no host"));
        }
        Ok(Url {
            host: host.to_ascii_lowercase(),
            port,
            target,
        })
    }

    pub fn href(&self) -> String {
        if self.port == 80 {
            format!("http://{}{}", self.host, self.target)
        } else {
            format!("http://{}:{}{}", self.host, self.port, self.target)
        }
    }

    /// `url` as a URL in the place this one is: absolute, root-relative or relative.
    pub fn join(&self, url: &str) -> Result<Url, String> {
        if url.contains("://") {
            return Url::parse(url);
        }
        let target = if url.starts_with('/') {
            url.to_string()
        } else {
            let dir = self.target.split('?').next().unwrap_or("/");
            let dir = &dir[..dir.rfind('/').map_or(0, |i| i + 1)];
            format!("{dir}{url}")
        };
        Ok(Url { target, ..self.clone() })
    }
}

impl Policy {
    /// The URL a program asked to fetch, as a place this policy lets it reach.
    pub fn resolve(&self, url: &str) -> Result<Url, String> {
        let parsed = if url.contains("://") {
            Url::parse(url)?
        } else {
            let base = self.base.as_deref().ok_or_else(|| {
                format!("fetch({url}): a relative URL needs --fetch-base, the origin the app's API lives at")
            })?;
            Url::parse(base)?.join(url)?
        };
        self.check(&parsed)?;
        Ok(parsed)
    }

    fn check(&self, url: &Url) -> Result<(), String> {
        let is_base = self
            .base
            .as_deref()
            .and_then(|b| Url::parse(b).ok())
            .is_some_and(|b| b.host == url.host && b.port == url.port);
        let listed = self.allow.iter().any(|entry| {
            let entry = entry.to_ascii_lowercase();
            entry == url.host || entry == format!("{}:{}", url.host, url.port)
        });
        if is_base || listed {
            Ok(())
        } else {
            Err(format!(
                "fetch to {}:{} is not allowed: name it with --fetch-allow {}",
                url.host, url.port, url.host
            ))
        }
    }
}

/// What came back.
pub struct Answer {
    pub status: u16,
    pub reason: String,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
    pub url: String,
    pub redirected: bool,
}

/// One request, redirects followed (up to five) with each place checked again, within the policy's time.
pub fn request(
    policy: &Policy,
    method: &str,
    url: &str,
    headers: &[(String, String)],
    body: Option<&[u8]>,
) -> Result<Answer, String> {
    let deadline = Instant::now() + policy.timeout;
    let mut url = policy.resolve(url)?;
    let (mut method, mut body) = (method.to_string(), body);
    let mut redirected = false;
    for _ in 0..6 {
        let answer = once(policy, &method, &url, headers, body, deadline)?;
        let location = answer
            .headers
            .iter()
            .find(|(k, _)| k == "location")
            .map(|(_, v)| v.clone());
        match (answer.status, location) {
            (301 | 302 | 303 | 307 | 308, Some(location)) => {
                url = url.join(&location)?;
                policy.check(&url)?;
                if answer.status == 303 || (matches!(answer.status, 301 | 302) && method == "POST") {
                    method = "GET".into();
                    body = None;
                }
                redirected = true;
            }
            _ => {
                return Ok(Answer {
                    url: url.href(),
                    redirected,
                    ..answer
                })
            }
        }
    }
    Err("fetch: too many redirects".into())
}

fn once(
    policy: &Policy,
    method: &str,
    url: &Url,
    headers: &[(String, String)],
    body: Option<&[u8]>,
    deadline: Instant,
) -> Result<Answer, String> {
    let left = || {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            Err(format!("fetch {}: timed out after {:?}", url.href(), policy.timeout))
        } else {
            Ok(left)
        }
    };
    let address = (url.host.as_str(), url.port)
        .to_socket_addrs()
        .map_err(|e| format!("fetch {}: {e}", url.href()))?
        .next()
        .ok_or_else(|| format!("fetch {}: no address", url.href()))?;
    let mut stream = TcpStream::connect_timeout(&address, left()?).map_err(|e| format!("fetch {}: {e}", url.href()))?;
    let mut head = format!(
        "{method} {} HTTP/1.1\r\nHost: {}\r\nConnection: close\r\nAccept-Encoding: identity\r\n",
        url.target,
        if url.port == 80 {
            url.host.clone()
        } else {
            format!("{}:{}", url.host, url.port)
        }
    );
    for (k, v) in headers {
        if !matches!(
            k.as_str(),
            "host" | "connection" | "content-length" | "accept-encoding" | "transfer-encoding"
        ) {
            head.push_str(&format!("{k}: {v}\r\n"));
        }
    }
    if let Some(body) = body {
        head.push_str(&format!("Content-Length: {}\r\n", body.len()));
    }
    head.push_str("\r\n");
    stream.set_write_timeout(Some(left()?)).map_err(|e| e.to_string())?;
    stream
        .write_all(head.as_bytes())
        .and_then(|()| body.map_or(Ok(()), |b| stream.write_all(b)))
        .map_err(|e| format!("fetch {}: {e}", url.href()))?;
    let mut raw = Vec::new();
    let mut chunk = [0u8; 16 << 10];
    loop {
        stream.set_read_timeout(Some(left()?)).map_err(|e| e.to_string())?;
        match stream.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => {
                raw.extend_from_slice(&chunk[..n]);
                if raw.len() > policy.max_body + (64 << 10) {
                    return Err(format!(
                        "fetch {}: the answer is larger than {} bytes",
                        url.href(),
                        policy.max_body
                    ));
                }
            }
            Err(e) if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => {
                return Err(format!("fetch {}: timed out after {:?}", url.href(), policy.timeout))
            }
            Err(e) => return Err(format!("fetch {}: {e}", url.href())),
        }
    }
    parse(&raw, url)
}

fn parse(raw: &[u8], url: &Url) -> Result<Answer, String> {
    let bad = || format!("fetch {}: the answer is not HTTP", url.href());
    let split = raw.windows(4).position(|w| w == b"\r\n\r\n").ok_or_else(bad)?;
    let head = std::str::from_utf8(&raw[..split]).map_err(|_| bad())?;
    let mut lines = head.split("\r\n");
    let mut status_line = lines.next().ok_or_else(bad)?.splitn(3, ' ');
    let status: u16 = status_line.nth(1).and_then(|s| s.parse().ok()).ok_or_else(bad)?;
    let reason = status_line.next().unwrap_or("").to_string();
    let headers: Vec<(String, String)> = lines
        .filter_map(|l| l.split_once(':'))
        .map(|(k, v)| (k.trim().to_ascii_lowercase(), v.trim().to_string()))
        .collect();
    let body = &raw[split + 4..];
    let chunked = headers
        .iter()
        .any(|(k, v)| k == "transfer-encoding" && v.to_ascii_lowercase().contains("chunked"));
    let body = if chunked {
        dechunk(body).ok_or_else(|| format!("fetch {}: a chunked answer that is cut short", url.href()))?
    } else {
        let length = headers
            .iter()
            .find(|(k, _)| k == "content-length")
            .and_then(|(_, v)| v.parse::<usize>().ok());
        match length {
            Some(n) if n <= body.len() => body[..n].to_vec(),
            Some(_) => return Err(format!("fetch {}: the answer is cut short", url.href())),
            None => body.to_vec(),
        }
    };
    Ok(Answer {
        status,
        reason,
        headers,
        body,
        url: url.href(),
        redirected: false,
    })
}

fn dechunk(mut data: &[u8]) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    loop {
        let line_end = data.windows(2).position(|w| w == b"\r\n")?;
        let size = usize::from_str_radix(
            std::str::from_utf8(&data[..line_end]).ok()?.split(';').next()?.trim(),
            16,
        )
        .ok()?;
        data = &data[line_end + 2..];
        if size == 0 {
            return Some(out);
        }
        if data.len() < size + 2 {
            return None;
        }
        out.extend_from_slice(&data[..size]);
        data = &data[size + 2..];
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn policy() -> Policy {
        Policy {
            base: Some("http://api.test:8080".into()),
            allow: vec!["cdn.test".into(), "edge.test:81".into()],
            timeout: Duration::from_secs(1),
            max_body: 1 << 20,
        }
    }

    #[test]
    fn urls_are_taken_apart_and_joined() {
        let u = Url::parse("http://Api.Test:8080/a/b?x=1#frag").unwrap();
        assert_eq!(
            (u.host.as_str(), u.port, u.target.as_str()),
            ("api.test", 8080, "/a/b?x=1")
        );
        assert_eq!(u.join("/c").unwrap().target, "/c");
        assert_eq!(u.join("d").unwrap().target, "/a/d");
        assert_eq!(Url::parse("http://h").unwrap().target, "/");
        assert!(Url::parse("https://h/").unwrap_err().contains("https"));
    }

    #[test]
    fn only_the_base_and_the_named_places_are_reachable() {
        let p = policy();
        assert_eq!(p.resolve("/posts").unwrap().href(), "http://api.test:8080/posts");
        assert!(p.resolve("http://cdn.test:9/x").is_ok());
        assert!(p.resolve("http://edge.test:81/x").is_ok());
        assert!(p
            .resolve("http://edge.test:82/x")
            .unwrap_err()
            .contains("--fetch-allow"));
        assert!(p
            .resolve("http://169.254.169.254/latest")
            .unwrap_err()
            .contains("not allowed"));
        let none = Policy::default();
        assert!(none.resolve("/posts").unwrap_err().contains("--fetch-base"));
    }

    #[test]
    fn answers_are_parsed_whole_or_chunked() {
        let url = Url::parse("http://h/").unwrap();
        let a = parse(b"HTTP/1.1 200 OK\r\nContent-Length: 3\r\n\r\nabcEXTRA", &url).unwrap();
        assert_eq!((a.status, a.body.as_slice()), (200, &b"abc"[..]));
        let c = parse(
            b"HTTP/1.1 404 Not Found\r\nTransfer-Encoding: chunked\r\n\r\n2\r\nhi\r\n4\r\n you\r\n0\r\n\r\n",
            &url,
        )
        .unwrap();
        assert_eq!(
            (c.status, c.reason.as_str(), c.body.as_slice()),
            (404, "Not Found", &b"hi you"[..])
        );
        assert!(parse(b"HTTP/1.1 200 OK\r\nContent-Length: 9\r\n\r\nab", &url).is_err());
    }
}
