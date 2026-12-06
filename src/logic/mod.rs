//! Components translated from TypeScript and React at build time (`compiler/src/translate.ts`), run in Rust.
//! No JavaScript engine is involved: the program is a tree of statements and expressions, and the
//! interpreter gives them JavaScript's meaning, as far as rendering code uses it.

mod builtins;
pub mod interp;
pub mod ir;
mod promise;
mod regexp;
mod render;
mod url;
pub mod value;

use interp::{Ctl, Interp};
use value::V;

/// A translated program, loaded once and rendered many times.
pub struct Logic {
    program: ir::Program,
}

/// What a call needs besides its arguments: `process.env` and the clock.
pub struct Host {
    pub env: serde_json::Value,
    /// Milliseconds since 1970, what `Date.now()` returns during this render.
    pub now: f64,
}

impl Logic {
    pub fn from_json(text: &str) -> Result<Logic, String> {
        let program: ir::Program = serde_json::from_str(text).map_err(|e| format!("translated program: {e}"))?;
        if program.version != 1 {
            return Err(format!("translated program version {} is not supported", program.version));
        }
        Ok(Logic { program })
    }

    pub fn entries(&self) -> impl Iterator<Item = &str> {
        self.program.entries.keys().map(String::as_str)
    }

    /// Calls an exported function with JSON arguments and writes what it returns as React would.
    pub fn render(&self, entry: &str, args: &[serde_json::Value], host: &Host) -> Result<String, String> {
        let id = self.program.entries.get(entry).ok_or_else(|| format!("{entry} is not an entry of this program"))?;
        let interp = Interp::new(&self.program, V::from_json(&host.env), host.now);
        let run = || -> Result<String, Ctl> {
            let f = interp.global(id)?;
            let args = args.iter().map(V::from_json).collect();
            let node = interp.call(&f, V::Undef, args)?;
            interp.run_jobs(None)?;
            let node = interp.await_value(node)?;
            // What the entry returns: an element is rendered, a string is the answer, anything else is written as JSON.
            match &node {
                V::Str(s) => Ok(s.to_string()),
                V::Obj(o) if !matches!(o.0.borrow().kind, value::Kind::Element) && !o.is_array() => interp.json_text(&node),
                _ => interp.render_to_string(&node),
            }
        };
        run().map_err(|e| match e {
            Ctl::Throw(v) => {
                let text = interp.to_str(&v).map(|s| s.to_string()).unwrap_or_else(|_| "an error".into());
                if interp.is_unsupported(&v) {
                    format!("not translatable yet: {}", text.trim_start_matches("LyiteUnsupported: "))
                } else {
                    format!("uncaught {text}")
                }
            }
            Ctl::Ret(_) | Ctl::Brk(_) | Ctl::Cont(_) => "control flow escaped a function".into(),
        })
    }
}
