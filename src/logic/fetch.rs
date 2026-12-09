//! `fetch` and `Response` for a program on a server. `fetch` goes where the server's [`crate::fetch::Policy`]
//! lets it and waits for the answer, so the promise it returns is already settled. A `Response` is what a
//! router's loader makes (`redirect()`, `data()`) and what `fetch` answers: a status, headers and a text body.

use super::interp::{Ctl, Interp, R};
use super::value::{Kind, O, V};

impl Interp<'_> {
    pub fn response_prototype(&self) -> O {
        self.cached_proto("Response.prototype", |p| {
            for (m, native) in [
                ("text", "response.text"),
                ("json", "response.json"),
                ("clone", "response.clone"),
            ] {
                p.set_own(m, self.native(native));
                p.hide(m);
            }
        })
    }

    fn headers_from(&self, list: Vec<(String, String)>) -> R<V> {
        let pairs = list
            .into_iter()
            .map(|(k, v)| self.array(vec![V::str(&k), V::str(&v)]))
            .collect();
        self.construct_headers(&self.array(pairs))
    }

    fn make_response(
        &self,
        status: u16,
        reason: &str,
        headers: V,
        body: Option<String>,
        url: &str,
        redirected: bool,
    ) -> V {
        let r = O::new(Kind::Plain, Some(self.response_prototype()));
        r.set_own("@@response", V::Bool(true));
        r.hide("@@response");
        r.set_own("@@body", body.map_or(V::Null, |b| V::str(&b)));
        r.hide("@@body");
        for (k, v) in [
            ("type", V::str("default")),
            ("url", V::str(url)),
            ("redirected", V::Bool(redirected)),
            ("status", V::Num(f64::from(status))),
            ("ok", V::Bool((200..300).contains(&status))),
            ("statusText", V::str(reason)),
            ("headers", headers),
            ("body", V::Null),
            ("bodyUsed", V::Bool(false)),
        ] {
            r.set_own(k, v);
        }
        V::Obj(r)
    }

    /// `new Response(body, { status, statusText, headers })`; the body is text.
    pub fn construct_response(&self, args: &[V]) -> R<V> {
        let a = |i: usize| args.get(i).cloned().unwrap_or(V::Undef);
        let (body, init) = (a(0), a(1));
        let body = if body.is_nullish() {
            None
        } else {
            Some(self.to_str(&body)?.to_string())
        };
        let field = |key: &str| -> R<V> {
            if init.is_nullish() {
                Ok(V::Undef)
            } else {
                self.get_str(&init, key)
            }
        };
        let status = match field("status")? {
            V::Undef => 200.0,
            s => s.num(),
        };
        if !(200.0..=599.0).contains(&status) || status.fract() != 0.0 {
            return Err(Ctl::Throw(self.error(
                "RangeError",
                "init[\"status\"] must be in the range of 200 to 599, inclusive.",
            )));
        }
        let reason = match field("statusText")? {
            V::Undef => String::new(),
            t => self.to_str(&t)?.to_string(),
        };
        let headers = self.construct_headers(&field("headers")?)?;
        Ok(self.make_response(status as u16, &reason, headers, body, "", false))
    }

    pub fn fetch_native(&self, name: &str, this: &V, args: &[V]) -> R<V> {
        let a = |i: usize| args.get(i).cloned().unwrap_or(V::Undef);
        match name {
            "response.text" | "response.json" => {
                let Some(o) = this.obj().filter(|o| o.own("@@response").is_some()) else {
                    return self.type_error("Illegal invocation");
                };
                if matches!(o.own("bodyUsed"), Some(super::value::Slot::Data(V::Bool(true)))) {
                    return Ok(self.rejected(self.error("TypeError", "Body is unusable: Body has already been read")));
                }
                o.set_own("bodyUsed", V::Bool(true));
                let text = match o.own("@@body") {
                    Some(super::value::Slot::Data(V::Str(s))) => s.to_string(),
                    _ => String::new(),
                };
                if name == "response.text" {
                    return self.resolved(V::str(&text));
                }
                match serde_json::from_str::<serde_json::Value>(&text) {
                    Ok(j) => self.resolved(V::from_json(&j)),
                    Err(e) => Ok(self.rejected(self.error("SyntaxError", &format!("Unexpected token in JSON: {e}")))),
                }
            }
            "response.clone" => {
                let o = this.obj().filter(|o| o.own("@@response").is_some());
                let Some(o) = o else {
                    return self.type_error("Illegal invocation");
                };
                let text = match o.own("@@body") {
                    Some(super::value::Slot::Data(V::Str(s))) => Some(s.to_string()),
                    _ => None,
                };
                let get = |k: &str| self.get_str(this, k);
                let headers = self.headers_from(self.header_list(&get("headers")?)?)?;
                Ok(self.make_response(
                    get("status")?.num() as u16,
                    &self.to_str(&get("statusText")?)?,
                    headers,
                    text,
                    &self.to_str(&get("url")?)?,
                    get("redirected")?.truthy(),
                ))
            }
            _ => {
                let failed = |m: String| Ok(self.rejected(self.error("TypeError", &format!("fetch failed: {m}"))));
                let Some(policy) = crate::fetch::policy() else {
                    return failed("fetch is off on this server: start it with --fetch-base or --fetch-allow".into());
                };
                let (input, init) = (a(0), a(1));
                let from = matches!(&input, V::Obj(o) if o.own("@@request").is_some());
                let field = |key: &str| -> R<V> {
                    let given = if init.is_nullish() {
                        V::Undef
                    } else {
                        self.get_str(&init, key)?
                    };
                    Ok(match given {
                        V::Undef if from => self.get_str(&input, key)?,
                        other => other,
                    })
                };
                let url = if from {
                    self.get_str(&input, "url")?
                } else {
                    input.clone()
                };
                let url = self.to_str(&url)?.to_string();
                let method = match field("method")? {
                    V::Undef => "GET".to_string(),
                    m => self.to_str(&m)?.to_ascii_uppercase(),
                };
                let headers = self.header_list(&self.construct_headers(&field("headers")?)?)?;
                let body = match field("body")? {
                    b if b.is_nullish() => None,
                    b => Some(self.to_str(&b)?.to_string()),
                };
                match crate::fetch::request(policy, &method, &url, &headers, body.as_deref().map(str::as_bytes)) {
                    Ok(answer) => {
                        let headers = self.headers_from(answer.headers)?;
                        let text = String::from_utf8_lossy(&answer.body).into_owned();
                        let response = self.make_response(
                            answer.status,
                            &answer.reason,
                            headers,
                            Some(text),
                            &answer.url,
                            answer.redirected,
                        );
                        self.resolved(response)
                    }
                    Err(message) => failed(message),
                }
            }
        }
    }
}
