//! What a translated program's `fetch` does on a server: HTTP and HTTPS to the places the person running the server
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
    /// Certificates (DER) of authorities to trust besides the system's, for an API behind a private one.
    pub ca: Vec<Vec<u8>>,
    /// The TLS settings, made the first time a secure fetch needs them.
    tls: OnceLock<Result<std::sync::Arc<rustls::ClientConfig>, String>>,
}

/// The certificates in a PEM file, each as DER.
pub fn read_pem_certificates(text: &[u8]) -> Result<Vec<Vec<u8>>, String> {
    use rustls::pki_types::{pem::PemObject, CertificateDer};
    let found: Result<Vec<Vec<u8>>, _> = CertificateDer::pem_slice_iter(text)
        .map(|c| c.map(|c| c.to_vec()))
        .collect();
    let found = found.map_err(|e| format!("not a PEM certificate file: {e}"))?;
    if found.is_empty() {
        return Err("no certificate in the file".into());
    }
    Ok(found)
}

static POLICY: OnceLock<Policy> = OnceLock::new();

/// Sets the policy of this process, once; a later call is ignored.
pub fn set_policy(policy: Policy) {
    let _ = POLICY.set(policy);
}

pub fn policy() -> Option<&'static Policy> {
    POLICY.get()
}

/// An `http://` or `https://` URL taken apart.
#[derive(Clone, Debug, PartialEq)]
pub struct Url {
    pub https: bool,
    pub host: String,
    pub port: u16,
    /// Path and query, starting with `/`.
    pub target: String,
}

impl Url {
    pub fn parse(text: &str) -> Result<Url, String> {
        if text.chars().any(|c| matches!(c, '\r' | '\n' | '\0')) {
            return Err("fetch: a URL cannot hold a line break or a NUL".into());
        }
        let (https, rest) = match text.split_once("://") {
            Some(("http", rest)) => (false, rest),
            Some(("https", rest)) => (true, rest),
            _ => return Err(format!("{text}: not an http or https URL")),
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
        let target = encode_target(&target);
        let authority = authority.rsplit('@').next().unwrap_or(authority);
        let (host, port) = match authority.rsplit_once(':') {
            Some((host, port)) if !port.is_empty() && port.chars().all(|c| c.is_ascii_digit()) => {
                (host, port.parse::<u16>().map_err(|_| format!("{text}: bad port"))?)
            }
            _ => (authority, if https { 443 } else { 80 }),
        };
        if host.is_empty() {
            return Err(format!("{text}: no host"));
        }
        if !host
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'))
        {
            return Err(format!("{text}: the host holds a character a host name cannot"));
        }
        Ok(Url {
            https,
            host: host.to_ascii_lowercase(),
            port,
            target,
        })
    }

    fn default_port(&self) -> u16 {
        if self.https {
            443
        } else {
            80
        }
    }

    pub fn href(&self) -> String {
        let scheme = if self.https { "https" } else { "http" };
        if self.port == self.default_port() {
            format!("{scheme}://{}{}", self.host, self.target)
        } else {
            format!("{scheme}://{}:{}{}", self.host, self.port, self.target)
        }
    }

    /// `url` as a URL in the place this one is: absolute, root-relative or relative.
    pub fn join(&self, url: &str) -> Result<Url, String> {
        if url.contains("://") {
            return Url::parse(url);
        }
        if url.chars().any(|c| matches!(c, '\r' | '\n' | '\0')) {
            return Err("fetch: a URL cannot hold a line break or a NUL".into());
        }
        let url = url.split('#').next().unwrap_or("");
        let target = if url.starts_with('/') {
            url.to_string()
        } else {
            let dir = self.target.split('?').next().unwrap_or("/");
            let dir = &dir[..dir.rfind('/').map_or(0, |i| i + 1)];
            format!("{dir}{url}")
        };
        Ok(Url {
            target: encode_target(&target),
            ..self.clone()
        })
    }
}

/// The path and query of a request as the WHATWG URL serializer writes them: a byte the set below does not allow
/// (a control character, space, `\"`, `<`, `>`, a backtick, `{`, `}` in the path, and any byte past ASCII) becomes
/// `%XX`; what is already `%XX` stays. The request line is built from this, so it can hold no space and no line break.
fn encode_target(target: &str) -> String {
    let (path, query) = match target.split_once('?') {
        Some((path, query)) => (path, Some(query)),
        None => (target, None),
    };
    let mut out = String::with_capacity(target.len());
    push_encoded(&mut out, path, true);
    if let Some(query) = query {
        out.push('?');
        push_encoded(&mut out, query, false);
    }
    out
}

fn push_encoded(out: &mut String, text: &str, in_path: bool) {
    for byte in text.bytes() {
        let escaped = !byte.is_ascii()
            || byte.is_ascii_control()
            || matches!(byte, b' ' | b'"' | b'<' | b'>')
            || (in_path && matches!(byte, b'`' | b'{' | b'}'));
        if escaped {
            out.push_str(&format!("%{byte:02X}"));
        } else {
            out.push(byte as char);
        }
    }
}

/// An HTTP token: what a method and a header name are made of.
fn is_token(text: &str) -> bool {
    !text.is_empty()
        && text
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "!#$%&'*+-.^_`|~".contains(c))
}

/// Whether `value` can be a header's value: no CR, LF or NUL, no other control character but a tab.
fn header_value_ok(value: &str) -> bool {
    value.chars().all(|c| c == '\t' || !c.is_control())
}

/// Whether an address is one of the public internet: not loopback, private, link-local (the cloud metadata
/// address among them), shared, unspecified, multicast or documentation space.
fn is_public(ip: std::net::IpAddr) -> bool {
    use std::net::IpAddr;
    match ip {
        IpAddr::V4(v4) => {
            let o = v4.octets();
            !(v4.is_private()
                || v4.is_loopback()
                || v4.is_link_local()
                || v4.is_unspecified()
                || v4.is_broadcast()
                || v4.is_multicast()
                || o[0] == 0
                || (o[0] == 100 && (64..128).contains(&o[1]))
                || (o[0] == 192 && o[1] == 0 && o[2] == 0)
                || (o[0] == 192 && o[1] == 0 && o[2] == 2)
                || (o[0] == 198 && (o[1] == 18 || o[1] == 19))
                || (o[0] == 198 && o[1] == 51 && o[2] == 100)
                || (o[0] == 203 && o[1] == 0 && o[2] == 113)
                || o[0] >= 240)
        }
        IpAddr::V6(v6) => {
            let s = v6.segments();
            let embedded = |hi: u16, lo: u16| {
                IpAddr::V4(std::net::Ipv4Addr::new(
                    (hi >> 8) as u8,
                    hi as u8,
                    (lo >> 8) as u8,
                    lo as u8,
                ))
            };
            if s[..5] == [0; 5] && s[5] == 0xffff {
                // IPv4-mapped (::ffff:a.b.c.d).
                return is_public(embedded(s[6], s[7]));
            }
            if s[..6] == [0; 6] {
                // IPv4-compatible (::a.b.c.d), which also holds `::` and `::1`.
                return is_public(embedded(s[6], s[7]));
            }
            if s[0] == 0x64 && s[1] == 0xff9b && s[2..6] == [0; 4] {
                // NAT64 (64:ff9b::/96): the address it reaches.
                return is_public(embedded(s[6], s[7]));
            }
            // Only global unicast (2000::/3) is public, less what carries or reserves another address: the local-use
            // NAT64 prefix (64:ff9b:1::/48) and site-local (fec0::/10) are outside it already; 6to4 (2002::/16)
            // is public only when the IPv4 it holds is; Teredo (2001::/32), the protocol assignments (2001::/23) and
            // documentation (2001:db8::/32) are not.
            if s[0] & 0xe000 != 0x2000 {
                return false;
            }
            if s[0] == 0x2002 {
                return is_public(embedded(s[1], s[2]));
            }
            !(s[0] == 0x2001 && (s[1] < 0x200 || s[1] == 0x0db8))
        }
    }
}

impl Policy {
    /// A policy that reaches nothing yet: `timeout` for one fetch, `max_body` for an answer.
    pub fn new(timeout: Duration, max_body: usize) -> Policy {
        Policy {
            timeout,
            max_body,
            ..Default::default()
        }
    }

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

    /// Whether the person running the server named this place by an address (`127.0.0.1:4000`, `localhost`): only
    /// then may the program reach a private, loopback or link-local address. A name that resolves to one is refused.
    fn names_private_place(&self, url: &Url) -> bool {
        let literal = url.host == "localhost" || url.host.parse::<std::net::IpAddr>().is_ok();
        let base = self
            .base
            .as_deref()
            .and_then(|b| Url::parse(b).ok())
            .is_some_and(|b| b.host == url.host && b.port == url.port);
        let listed = self.allow.iter().any(|entry| self.entry_names(entry, url));
        literal && (base || listed)
    }

    /// Whether an `--fetch-allow` entry names this place: `host`, `host:port`, or either with `http://` or `https://`
    /// in front, which then names that scheme only.
    fn entry_names(&self, entry: &str, url: &Url) -> bool {
        let entry = entry.to_ascii_lowercase();
        let (scheme, rest) = match entry.split_once("://") {
            Some((scheme, rest)) => (Some(scheme.to_string()), rest.trim_end_matches('/').to_string()),
            None => (None, entry.clone()),
        };
        if scheme.is_some_and(|scheme| (scheme == "https") != url.https || !matches!(scheme.as_str(), "http" | "https"))
        {
            return false;
        }
        rest == url.host || rest == format!("{}:{}", url.host, url.port)
    }

    fn check(&self, url: &Url) -> Result<(), String> {
        let is_base = self
            .base
            .as_deref()
            .and_then(|b| Url::parse(b).ok())
            .is_some_and(|b| b.https == url.https && b.host == url.host && b.port == url.port);
        let listed = self.allow.iter().any(|entry| self.entry_names(entry, url));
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

/// One connection, plain or through TLS.
enum Connection {
    Plain(TcpStream),
    Tls(Box<rustls::StreamOwned<rustls::ClientConnection, TcpStream>>),
}

impl Read for Connection {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        match self {
            Connection::Plain(s) => s.read(buf),
            Connection::Tls(s) => s.read(buf),
        }
    }
}

impl Write for Connection {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        match self {
            Connection::Plain(s) => s.write(buf),
            Connection::Tls(s) => s.write(buf),
        }
    }
    fn flush(&mut self) -> std::io::Result<()> {
        match self {
            Connection::Plain(s) => s.flush(),
            Connection::Tls(s) => s.flush(),
        }
    }
}

/// The cryptography TLS runs on: `ring`'s, with the key exchanges and ciphers rustls ships for it. That provider has no
/// post-quantum key exchange (which is why rustls marks it deprecated); the one that has needs a C toolchain to build.
#[allow(deprecated)]
fn crypto_provider() -> std::sync::Arc<rustls::crypto::CryptoProvider> {
    std::sync::Arc::new(rustls::crypto::ring::default_provider())
}

/// The TLS settings every secure fetch uses: the certificates the operating system trusts and any the person named
/// (`--fetch-ca`), the server's name checked against its certificate, TLS 1.2 and 1.3. Nothing turns the checks off.
fn tls_config(policy: &Policy) -> Result<std::sync::Arc<rustls::ClientConfig>, String> {
    policy
        .tls
        .get_or_init(|| {
            let mut roots = rustls::RootCertStore::empty();
            let found = rustls_native_certs::load_native_certs();
            roots.add_parsable_certificates(found.certs);
            for der in &policy.ca {
                roots
                    .add(rustls::pki_types::CertificateDer::from(der.clone()))
                    .map_err(|e| format!("fetch over https: a certificate given with --fetch-ca is not usable: {e}"))?;
            }
            if roots.is_empty() {
                return Err(
                    "fetch over https: the system has no trusted certificates to check a server against".into(),
                );
            }
            let config = rustls::ClientConfig::builder_with_provider(crypto_provider())
                .with_safe_default_protocol_versions()
                .map_err(|e| format!("fetch over https: {e}"))?
                .with_root_certificates(roots)
                .with_no_client_auth();
            Ok(std::sync::Arc::new(config))
        })
        .clone()
}

/// What came back.
#[derive(Debug)]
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
    let mut headers = headers.to_vec();
    let mut redirected = false;
    for _ in 0..6 {
        let answer = once(policy, &method, &url, &headers, body, deadline)?;
        let location = answer
            .headers
            .iter()
            .find(|(k, _)| k == "location")
            .map(|(_, v)| v.clone());
        match (answer.status, location) {
            (301 | 302 | 303 | 307 | 308, Some(location)) => {
                let next = url.join(&location)?;
                if url.https && !next.https {
                    return Err(format!(
                        "fetch {}: redirected from https to {}, which is not followed",
                        url.href(),
                        next.href()
                    ));
                }
                policy.check(&next)?;
                // As the Fetch standard has it: to another origin the credentials do not go along, and a 303, or a
                // 301 or 302 after a POST, asks again with GET and no body.
                if (next.https, &next.host, next.port) != (url.https, &url.host, url.port) {
                    headers.retain(|(k, _)| {
                        !matches!(
                            k.to_ascii_lowercase().as_str(),
                            "authorization" | "cookie" | "proxy-authorization"
                        )
                    });
                }
                if (answer.status == 303 && method != "HEAD")
                    || (matches!(answer.status, 301 | 302) && method == "POST")
                {
                    method = "GET".into();
                    body = None;
                    headers.retain(|(k, _)| {
                        !matches!(
                            k.to_ascii_lowercase().as_str(),
                            "content-type" | "content-encoding" | "content-language" | "content-location"
                        )
                    });
                }
                url = next;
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
    if !is_token(method) {
        return Err(format!("fetch {}: {method:?} is not an HTTP method", url.href()));
    }
    for (k, v) in headers {
        if !is_token(k) || !header_value_ok(v) {
            return Err(format!(
                "fetch {}: the header {k:?} holds a character a header cannot",
                url.href()
            ));
        }
    }
    // Every address the name has is looked at, and only one that is public (or one the person named by its
    // address) is connected to: an allowed name that resolves to a private place is not a way in.
    let private_ok = policy.names_private_place(url);
    let addresses: Vec<_> = (url.host.as_str(), url.port)
        .to_socket_addrs()
        .map_err(|e| format!("fetch {}: {e}", url.href()))?
        .filter(|a| private_ok || is_public(a.ip()))
        .collect();
    if addresses.is_empty() {
        return Err(format!(
            "fetch {}: it is not a public address; to reach a private one, name it by its address in --fetch-allow",
            url.href()
        ));
    }
    let mut stream = None;
    let mut last = String::new();
    for address in addresses {
        match TcpStream::connect_timeout(&address, left()?) {
            Ok(s) => {
                stream = Some(s);
                break;
            }
            Err(e) => last = e.to_string(),
        }
    }
    let tcp = stream.ok_or_else(|| format!("fetch {}: {last}", url.href()))?;
    // The timeouts are set on the socket, and the secure connection reads and writes through it.
    let control = tcp.try_clone().map_err(|e| format!("fetch {}: {e}", url.href()))?;
    let timed_out = || format!("fetch {}: timed out after {:?}", url.href(), policy.timeout);
    let mut stream = if url.https {
        let name = rustls::pki_types::ServerName::try_from(url.host.clone())
            .map_err(|e| format!("fetch {}: {e}", url.href()))?;
        let mut connection = rustls::ClientConnection::new(tls_config(policy)?, name)
            .map_err(|e| format!("fetch {}: {e}", url.href()))?;
        // The handshake is driven here, a step at a time, so that each step waits only for what is left of the
        // deadline: a server that accepts the connection and then says nothing times out like any other.
        let mut tcp = tcp;
        while connection.is_handshaking() {
            let left = left()?;
            control.set_read_timeout(Some(left)).map_err(|e| e.to_string())?;
            control.set_write_timeout(Some(left)).map_err(|e| e.to_string())?;
            match connection.complete_io(&mut tcp) {
                Ok(_) => {}
                Err(e) if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => {
                    return Err(timed_out())
                }
                Err(e) => return Err(format!("fetch {}: {e}", url.href())),
            }
        }
        Connection::Tls(Box::new(rustls::StreamOwned::new(connection, tcp)))
    } else {
        Connection::Plain(tcp)
    };
    let mut head = format!(
        "{method} {} HTTP/1.1\r\nHost: {}\r\nConnection: close\r\nAccept-Encoding: identity\r\n",
        url.target,
        if url.port == url.default_port() {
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
    control.set_write_timeout(Some(left()?)).map_err(|e| e.to_string())?;
    stream
        .write_all(head.as_bytes())
        .and_then(|()| body.map_or(Ok(()), |b| stream.write_all(b)))
        .map_err(|e| format!("fetch {}: {e}", url.href()))?;
    let mut raw = Vec::new();
    let mut unclean = false;
    let mut chunk = [0u8; 16 << 10];
    loop {
        control.set_read_timeout(Some(left()?)).map_err(|e| e.to_string())?;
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
            // A server that closes the connection without the TLS goodbye. That ends the answer only when the answer
            // says where it ends (a length, or the last chunk): checked below, once it is read.
            Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof && url.https && !raw.is_empty() => {
                unclean = true;
                break;
            }
            Err(e) if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => {
                return Err(format!("fetch {}: timed out after {:?}", url.href(), policy.timeout))
            }
            Err(e) => return Err(format!("fetch {}: {e}", url.href())),
        }
    }
    let answer = parse(&raw, url, policy.max_body)?;
    // Without the goodbye, a body that ran to the end of the connection could be cut anywhere.
    let framed = answer.headers.iter().any(|(k, v)| {
        k == "content-length" || (k == "transfer-encoding" && v.to_ascii_lowercase().contains("chunked"))
    }) || matches!(answer.status, 204 | 304);
    if unclean && !framed {
        return Err(format!(
            "fetch {}: the connection ended without closing TLS, and the answer does not say how long it is",
            url.href()
        ));
    }
    Ok(answer)
}

fn parse(raw: &[u8], url: &Url, max_body: usize) -> Result<Answer, String> {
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
        dechunk(body, max_body)
            .ok_or_else(|| format!("fetch {}: a chunked answer that is cut short or too large", url.href()))?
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

/// The body of a chunked answer. A chunk larger than `max`, or a body that grows past it, is refused, and the size
/// arithmetic cannot wrap: a size is whatever the other end wrote.
fn dechunk(mut data: &[u8], max: usize) -> Option<Vec<u8>> {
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
        if size > max || out.len().checked_add(size)? > max {
            return None;
        }
        let end = size.checked_add(2)?;
        if data.len() < end {
            return None;
        }
        out.extend_from_slice(&data[..size]);
        data = &data[end..];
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
            ..Default::default()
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
        let secure = Url::parse("https://H:8443/a?b=1").unwrap();
        assert_eq!(
            (secure.https, secure.port, secure.href().as_str()),
            (true, 8443, "https://h:8443/a?b=1")
        );
        assert_eq!(Url::parse("https://h/").unwrap().port, 443);
        assert_eq!(Url::parse("https://h/").unwrap().href(), "https://h/");
        assert!(Url::parse("ftp://h/").is_err());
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
        let a = parse(b"HTTP/1.1 200 OK\r\nContent-Length: 3\r\n\r\nabcEXTRA", &url, 1 << 20).unwrap();
        assert_eq!((a.status, a.body.as_slice()), (200, &b"abc"[..]));
        let c = parse(
            b"HTTP/1.1 404 Not Found\r\nTransfer-Encoding: chunked\r\n\r\n2\r\nhi\r\n4\r\n you\r\n0\r\n\r\n",
            &url,
            1 << 20,
        )
        .unwrap();
        assert_eq!(
            (c.status, c.reason.as_str(), c.body.as_slice()),
            (404, "Not Found", &b"hi you"[..])
        );
        assert!(parse(b"HTTP/1.1 200 OK\r\nContent-Length: 9\r\n\r\nab", &url, 1 << 20).is_err());
    }

    #[test]
    fn a_chunk_size_the_other_end_wrote_cannot_wrap_or_exceed_the_limit() {
        let url = Url::parse("http://h/").unwrap();
        let head = "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n";
        for size in [
            "ffffffffffffffff",
            "fffffffffffffffe",
            "fffffffffffffffd",
            "7fffffffffffffff",
            "100000000",
        ] {
            let raw = format!("{head}{size}\r\nab\r\n0\r\n\r\n");
            let err = parse(raw.as_bytes(), &url, 1 << 20).err().unwrap();
            assert!(err.contains("cut short or too large"), "{size}: {err}");
        }
        // Chunks that each fit but together pass the limit.
        let raw = format!("{head}3\r\nabc\r\n3\r\ndef\r\n0\r\n\r\n");
        assert!(parse(raw.as_bytes(), &url, 5).is_err());
        assert_eq!(parse(raw.as_bytes(), &url, 6).unwrap().body, b"abcdef");
    }

    #[test]
    fn a_request_cannot_be_split() {
        for url in [
            "http://h/a\r\nX: y",
            "http://h/a\nb",
            "http://h/\0",
            "http://h\r\n/",
            "http://h x/",
        ] {
            assert!(Url::parse(url).is_err(), "{url:?}");
        }
        let url = Url::parse("http://h/a b/\u{e9}?q=\"x\" y&z=<1>#frag").unwrap();
        assert_eq!(url.target, "/a%20b/%C3%A9?q=%22x%22%20y&z=%3C1%3E");
        assert!(url.join("/x\r\nHost: evil").is_err());
        assert_eq!(url.join("/p`{q}?r={1}").unwrap().target, "/p%60%7Bq%7D?r={1}");
        assert!(is_token("GET") && is_token("X-Custom_1"));
        for bad in ["", "GE T", "GET\r\n", "A:B", "a b"] {
            assert!(!is_token(bad), "{bad:?}");
        }
        assert!(header_value_ok("text/html; q=0.8\tx"));
        for bad in ["a\r\nb: c", "a\nb", "a\rb", "a\0b"] {
            assert!(!header_value_ok(bad), "{bad:?}");
        }
        let policy = Policy {
            base: Some("http://127.0.0.1:1".into()),
            timeout: Duration::from_secs(1),
            max_body: 1024,
            ..Default::default()
        };
        let bad_method = request(&policy, "GET /x HTTP/1.1\r\nX:", "/a", &[], None).unwrap_err();
        assert!(bad_method.contains("not an HTTP method"), "{bad_method}");
        let bad_header = request(&policy, "GET", "/a", &[("x\r\ny".into(), "1".into())], None).unwrap_err();
        assert!(bad_header.contains("header"), "{bad_header}");
        let bad_value = request(&policy, "GET", "/a", &[("x".into(), "1\r\nHost: e".into())], None).unwrap_err();
        assert!(bad_value.contains("header"), "{bad_value}");
    }

    #[test]
    fn private_places_need_naming_by_address() {
        for ip in [
            "127.0.0.1",
            "10.1.2.3",
            "172.16.0.1",
            "192.168.1.1",
            "169.254.169.254",
            "0.0.0.0",
            "100.64.0.1",
            "::1",
            "fe80::1",
            "fd00::1",
            "::ffff:10.0.0.1",
        ] {
            assert!(!is_public(ip.parse().unwrap()), "{ip}");
        }
        for ip in ["8.8.8.8", "93.184.216.34", "2606:4700::1111"] {
            assert!(is_public(ip.parse().unwrap()), "{ip}");
        }
        let p = policy();
        let named = Url::parse("http://api.test:8080/").unwrap();
        assert!(!p.names_private_place(&named), "a name is not an address");
        let ip = Policy {
            allow: vec!["127.0.0.1:4000".into(), "10.0.0.5".into()],
            ..policy()
        };
        assert!(ip.names_private_place(&Url::parse("http://127.0.0.1:4000/").unwrap()));
        assert!(ip.names_private_place(&Url::parse("http://10.0.0.5:99/").unwrap()));
        assert!(!ip.names_private_place(&Url::parse("http://127.0.0.1:4001/").unwrap()));
        assert!(!ip.names_private_place(&Url::parse("http://169.254.169.254/").unwrap()));
    }

    /// One answer, then the server is gone: where the request went and what it held.
    fn serve_once(answer: &'static str) -> (u16, std::thread::JoinHandle<String>) {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let handle = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut buf = [0u8; 4096];
            let n = stream.read(&mut buf).unwrap();
            stream.write_all(answer.as_bytes()).unwrap();
            String::from_utf8_lossy(&buf[..n]).into_owned()
        });
        (port, handle)
    }

    #[test]
    fn a_redirect_is_checked_again_and_the_request_goes_out_encoded() {
        let (port, seen) =
            serve_once("HTTP/1.1 302 Found\r\nLocation: http://169.254.169.254/latest\r\nContent-Length: 0\r\n\r\n");
        let policy = Policy {
            base: Some(format!("http://127.0.0.1:{port}")),
            timeout: Duration::from_secs(2),
            max_body: 1024,
            ..Default::default()
        };
        let err = request(&policy, "GET", "/a b?x=\"1\"", &[], None).err().unwrap();
        assert!(err.contains("169.254.169.254") && err.contains("not allowed"), "{err}");
        let sent = seen.join().unwrap();
        assert!(
            sent.starts_with("GET /a%20b?x=%221%22 HTTP/1.1\r\nHost: 127.0.0.1:"),
            "{sent}"
        );
        // A redirect to a host that was named is followed, and a private address it resolves to is still checked.
        let (port, _) = serve_once("HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok");
        let policy = Policy {
            allow: vec![format!("localhost:{port}")],
            timeout: Duration::from_secs(2),
            max_body: 1024,
            ..Default::default()
        };
        let ok = request(&policy, "GET", &format!("http://localhost:{port}/"), &[], None).unwrap();
        assert_eq!(ok.body, b"ok");
    }

    fn fixture(name: &str) -> Vec<u8> {
        std::fs::read(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("tests/fixtures/tls")
                .join(name),
        )
        .unwrap()
    }

    /// An https server on this machine, with the certificate and key of the fixture named, that answers one request.
    fn serve_tls(cert: &str, key: &str, answer: &'static str) -> u16 {
        serve_tls_closing(cert, key, answer, true)
    }

    /// As [serve_tls]; `goodbye` false drops the connection without TLS's close_notify.
    fn serve_tls_closing(cert: &str, key: &str, answer: &'static str, goodbye: bool) -> u16 {
        use rustls::pki_types::{pem::PemObject, CertificateDer, PrivateKeyDer};
        let certs = vec![CertificateDer::from_pem_slice(&fixture(cert)).unwrap()];
        let key = PrivateKeyDer::from_pem_slice(&fixture(key)).unwrap();
        let config = rustls::ServerConfig::builder_with_provider(crypto_provider())
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_no_client_auth()
            .with_single_cert(certs, key)
            .unwrap();
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            let (tcp, _) = listener.accept().unwrap();
            let connection = rustls::ServerConnection::new(std::sync::Arc::new(config)).unwrap();
            let mut stream = rustls::StreamOwned::new(connection, tcp);
            let mut buf = [0u8; 2048];
            // A client that refuses the certificate never sends a request: both ends just stop.
            if stream.read(&mut buf).is_ok() {
                let _ = stream.write_all(answer.as_bytes());
                if goodbye {
                    stream.conn.send_close_notify();
                }
                let _ = stream.flush();
                if !goodbye {
                    // The socket goes away as it is: no close_notify.
                    let _ = stream.sock.shutdown(std::net::Shutdown::Both);
                }
            }
        });
        port
    }

    fn secure_policy(port: u16, ca: Vec<Vec<u8>>) -> Policy {
        Policy {
            allow: vec![format!("localhost:{port}")],
            timeout: Duration::from_secs(5),
            max_body: 1 << 20,
            ca,
            ..Default::default()
        }
    }

    #[test]
    fn https_reads_the_answer_of_a_server_whose_certificate_is_trusted() {
        let port = serve_tls(
            "cert.pem",
            "key.pem",
            "HTTP/1.1 200 OK\r\nContent-Length: 6\r\n\r\nsecure",
        );
        let ca = read_pem_certificates(&fixture("ca.pem")).unwrap();
        let answer = request(
            &secure_policy(port, ca),
            "GET",
            &format!("https://localhost:{port}/x"),
            &[],
            None,
        )
        .unwrap();
        assert_eq!((answer.status, answer.body.as_slice()), (200, &b"secure"[..]));
        assert_eq!(answer.url, format!("https://localhost:{port}/x"));
    }

    #[test]
    fn https_refuses_a_certificate_nobody_trusts_and_one_for_another_name() {
        // Not trusted: the system does not know the fixture's authority.
        let port = serve_tls("cert.pem", "key.pem", "HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n");
        let err = request(
            &secure_policy(port, vec![]),
            "GET",
            &format!("https://localhost:{port}/"),
            &[],
            None,
        )
        .unwrap_err();
        assert!(
            err.to_lowercase().contains("certificate") || err.contains("UnknownIssuer"),
            "{err}"
        );
        // Trusted, but made for another name than the one asked for.
        let port = serve_tls(
            "other.pem",
            "other-key.pem",
            "HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n",
        );
        let ca = read_pem_certificates(&fixture("ca.pem")).unwrap();
        let err = request(
            &secure_policy(port, ca),
            "GET",
            &format!("https://localhost:{port}/"),
            &[],
            None,
        )
        .unwrap_err();
        assert!(
            err.to_lowercase().contains("certificate") || err.contains("NotValidForName"),
            "{err}"
        );
        // Plain text to a secure port is not an answer.
        assert!(read_pem_certificates(b"not a certificate").is_err());
    }

    /// Needs the internet: a real server, checked against the system's own certificates. Run with `--ignored`.
    #[test]
    #[ignore]
    fn https_reaches_a_public_server_with_the_systems_certificates() {
        let policy = Policy {
            allow: vec!["example.com".into()],
            timeout: Duration::from_secs(10),
            max_body: 1 << 20,
            ..Default::default()
        };
        let answer = request(&policy, "GET", "https://example.com/", &[], None).unwrap();
        assert_eq!(answer.status, 200);
        assert!(String::from_utf8_lossy(&answer.body).contains("Example Domain"));
    }

    #[test]
    fn a_secure_answer_cut_off_without_the_goodbye_is_an_error_unless_its_framing_is_whole() {
        let ca = read_pem_certificates(&fixture("ca.pem")).unwrap();
        let get = |port: u16| {
            request(
                &secure_policy(port, ca.clone()),
                "GET",
                &format!("https://localhost:{port}/"),
                &[],
                None,
            )
        };
        // Says ten bytes, sends three, drops the connection: cut short.
        let port = serve_tls_closing(
            "cert.pem",
            "key.pem",
            "HTTP/1.1 200 OK\r\nContent-Length: 10\r\n\r\nabc",
            false,
        );
        assert!(get(port).unwrap_err().contains("cut short"));
        // No length and no goodbye: the end could be anywhere.
        let port = serve_tls_closing(
            "cert.pem",
            "key.pem",
            "HTTP/1.1 200 OK\r\nConnection: close\r\n\r\nabc",
            false,
        );
        assert!(get(port).unwrap_err().contains("without closing TLS"));
        // A chunked answer whose last chunk never came.
        let port = serve_tls_closing(
            "cert.pem",
            "key.pem",
            "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n3\r\nabc\r\n",
            false,
        );
        assert!(get(port).is_err());
        // The length is met: the goodbye is not needed. And a goodbye ends an answer that has no length.
        let port = serve_tls_closing(
            "cert.pem",
            "key.pem",
            "HTTP/1.1 200 OK\r\nContent-Length: 3\r\n\r\nabc",
            false,
        );
        assert_eq!(get(port).unwrap().body, b"abc");
        let port = serve_tls("cert.pem", "key.pem", "HTTP/1.1 200 OK\r\nConnection: close\r\n\r\nabc");
        assert_eq!(get(port).unwrap().body, b"abc");
    }

    #[test]
    fn a_secure_server_that_never_answers_times_out_at_the_fetch_timeout() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        // Accepts the connection and holds it open, saying nothing.
        let holder = std::thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            std::thread::sleep(Duration::from_secs(4));
            drop(stream);
        });
        let policy = Policy {
            timeout: Duration::from_millis(600),
            ..secure_policy(port, read_pem_certificates(&fixture("ca.pem")).unwrap())
        };
        let started = Instant::now();
        let err = request(&policy, "GET", &format!("https://localhost:{port}/"), &[], None).unwrap_err();
        assert!(err.contains("timed out"), "{err}");
        assert!(started.elapsed() < Duration::from_secs(3), "{:?}", started.elapsed());
        drop(holder);
    }

    fn redirecting(status: u16, to: &str) -> String {
        format!("HTTP/1.1 {status} Moved\r\nLocation: {to}\r\nContent-Length: 0\r\n\r\n")
    }

    const OK: &str = "HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok";

    #[test]
    fn a_redirect_to_another_origin_leaves_the_credentials_behind() {
        // The second server is `localhost` and the first `127.0.0.1`: another host, so another origin.
        let (ports, seen) = {
            let first = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            let second = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            let ports = vec![first.local_addr().unwrap().port(), second.local_addr().unwrap().port()];
            let answers = [
                redirecting(302, &format!("http://localhost:{}/b", ports[1])),
                OK.to_string(),
            ];
            let handle = std::thread::spawn(move || {
                let mut seen = Vec::new();
                for (listener, answer) in [first, second].into_iter().zip(answers) {
                    let (mut stream, _) = listener.accept().unwrap();
                    let mut buf = [0u8; 4096];
                    let n = stream.read(&mut buf).unwrap();
                    seen.push(String::from_utf8_lossy(&buf[..n]).into_owned());
                    stream.write_all(answer.as_bytes()).unwrap();
                }
                seen
            });
            (ports, handle)
        };
        let policy = Policy {
            allow: vec![format!("127.0.0.1:{}", ports[0]), format!("localhost:{}", ports[1])],
            timeout: Duration::from_secs(5),
            max_body: 1024,
            ..Default::default()
        };
        let headers: Vec<(String, String)> = [
            ("Authorization", "Bearer secret"),
            ("cookie", "s=1"),
            ("Proxy-Authorization", "x"),
            ("x-keep", "yes"),
        ]
        .iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect();
        let answer = request(
            &policy,
            "GET",
            &format!("http://127.0.0.1:{}/a", ports[0]),
            &headers,
            None,
        )
        .unwrap();
        assert_eq!(answer.body, b"ok");
        let seen = seen.join().unwrap();
        let (first, second) = (seen[0].to_lowercase(), seen[1].to_lowercase());
        assert!(
            first.contains("authorization: bearer secret") && first.contains("cookie: s=1"),
            "{first}"
        );
        assert!(second.contains("x-keep: yes"), "{second}");
        for dropped in ["authorization", "cookie", "proxy-authorization"] {
            assert!(
                !second.contains(dropped),
                "{dropped} went to the other origin: {second}"
            );
        }
    }

    #[test]
    fn a_redirect_to_the_same_origin_keeps_the_credentials() {
        let first = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = first.local_addr().unwrap().port();
        let handle = std::thread::spawn(move || {
            let mut seen = Vec::new();
            for answer in [redirecting(302, "/next"), OK.to_string()] {
                let (mut stream, _) = first.accept().unwrap();
                let mut buf = [0u8; 4096];
                let n = stream.read(&mut buf).unwrap();
                seen.push(String::from_utf8_lossy(&buf[..n]).to_lowercase());
                stream.write_all(answer.as_bytes()).unwrap();
            }
            seen
        });
        let policy = Policy::new(Duration::from_secs(5), 1024);
        let policy = Policy {
            base: Some(format!("http://127.0.0.1:{port}")),
            ..policy
        };
        request(
            &policy,
            "GET",
            "/a",
            &[("Authorization".into(), "Bearer t".into())],
            None,
        )
        .unwrap();
        let seen = handle.join().unwrap();
        assert!(
            seen[1].starts_with("get /next ") && seen[1].contains("authorization: bearer t"),
            "{}",
            seen[1]
        );
    }

    #[test]
    fn a_303_and_a_post_redirected_by_301_or_302_ask_again_with_get_and_no_body() {
        for (status, method, becomes_get) in [
            (303, "POST", true),
            (303, "PUT", true),
            (301, "POST", true),
            (302, "POST", true),
            (307, "POST", false),
            (308, "POST", false),
            (302, "PUT", false),
        ] {
            let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            let port = listener.local_addr().unwrap().port();
            let handle = std::thread::spawn(move || {
                let mut seen = Vec::new();
                for answer in [redirecting(status, "/next"), OK.to_string()] {
                    let (mut stream, _) = listener.accept().unwrap();
                    // The head and the body arrive apart: read until the client has said all it will.
                    stream.set_read_timeout(Some(Duration::from_millis(150))).unwrap();
                    let (mut buf, mut got) = ([0u8; 4096], Vec::new());
                    while let Ok(n) = stream.read(&mut buf) {
                        if n == 0 {
                            break;
                        }
                        got.extend_from_slice(&buf[..n]);
                    }
                    seen.push(String::from_utf8_lossy(&got).to_lowercase());
                    stream.write_all(answer.as_bytes()).unwrap();
                }
                seen
            });
            let policy = Policy {
                base: Some(format!("http://127.0.0.1:{port}")),
                ..Policy::new(Duration::from_secs(5), 1024)
            };
            let headers = [("Content-Type".to_string(), "text/plain".to_string())];
            request(&policy, method, "/a", &headers, Some(b"payload")).unwrap();
            let again = handle.join().unwrap().remove(1);
            if becomes_get {
                assert!(again.starts_with("get /next "), "{status} {method}: {again}");
                assert!(
                    !again.contains("payload") && !again.contains("content-length") && !again.contains("content-type"),
                    "{status} {method}: {again}"
                );
            } else {
                assert!(
                    again.starts_with(&format!("{} /next ", method.to_lowercase())),
                    "{status} {method}: {again}"
                );
                assert!(again.contains("payload"), "{status} {method}: {again}");
            }
        }
    }

    #[test]
    fn a_redirect_from_https_to_http_is_not_followed_and_the_scheme_is_part_of_what_is_allowed() {
        let port = serve_tls(
            "cert.pem",
            "key.pem",
            &*Box::leak(redirecting(302, "http://localhost:1/x").into_boxed_str()),
        );
        let ca = read_pem_certificates(&fixture("ca.pem")).unwrap();
        let policy = Policy {
            allow: vec![format!("localhost:{port}"), "localhost:1".into()],
            ..secure_policy(port, ca)
        };
        let err = request(&policy, "GET", &format!("https://localhost:{port}/"), &[], None).unwrap_err();
        assert!(err.contains("https to http://localhost:1/x"), "{err}");
        // The scheme is matched along with the host and the port.
        let base = Policy {
            base: Some("https://api.test:8443".into()),
            ..Policy::default()
        };
        assert!(base.resolve("/a").is_ok());
        assert!(base
            .resolve("http://api.test:8443/a")
            .unwrap_err()
            .contains("not allowed"));
        let listed = Policy {
            allow: vec![
                "https://only.test".into(),
                "http://plain.test:81".into(),
                "both.test".into(),
            ],
            ..Policy::default()
        };
        assert!(listed.resolve("https://only.test/").is_ok());
        assert!(listed.resolve("http://only.test:443/").is_err());
        assert!(listed.resolve("http://plain.test:81/").is_ok());
        assert!(listed.resolve("https://plain.test:81/").is_err());
        assert!(listed.resolve("http://both.test/").is_ok() && listed.resolve("https://both.test/").is_ok());
    }
}
