//! What the standard library has that the runtime does not, and which names the libraries a program was written
//! against declare: the translator has no type checker, so what the checker knew of a global is read off the
//! declaration files of `typescript/lib` and `@types/node` that the tsconfig selects.

use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use super::tsconfig::Options;

/// `builtins.json`: each built-in the runtime has (`true`) or lacks (`false`).
pub struct Registry {
    globals: HashMap<String, bool>,
    members: HashMap<String, HashMap<String, bool>>,
}

pub fn registry() -> &'static Registry {
    static REGISTRY: OnceLock<Registry> = OnceLock::new();
    REGISTRY.get_or_init(|| {
        let raw: Value = serde_json::from_str(include_str!("../../compiler/src/builtins.json")).expect("builtins.json");
        let flags = |v: &Value| -> HashMap<String, bool> {
            v.as_object()
                .map(|o| {
                    o.iter()
                        .filter_map(|(k, v)| v.as_bool().map(|b| (k.clone(), b)))
                        .collect()
                })
                .unwrap_or_default()
        };
        let members = raw["members"]
            .as_object()
            .map(|o| o.iter().map(|(k, v)| (k.clone(), flags(v))).collect())
            .unwrap_or_default();
        Registry {
            globals: flags(&raw["globals"]),
            members,
        }
    })
}

impl Registry {
    pub fn knows(&self, name: &str) -> bool {
        self.globals.contains_key(name)
    }

    /// A global the runtime lacks (`BigInt`, `Atomics`).
    pub fn global_missing(&self, name: &str) -> bool {
        self.globals.get(name) == Some(&false)
    }

    /// A member of a built-in, named by its owner, that the runtime lacks.
    pub fn member_missing(&self, owner: &str, name: &str) -> bool {
        self.members.get(owner).and_then(|m| m.get(name)) == Some(&false)
    }

    pub fn path_missing(&self, path: &str) -> bool {
        match path.rfind('.') {
            None => self.global_missing(path),
            Some(dot) => self.member_missing(&path[..dot], &path[dot + 1..]),
        }
    }
}

/// The global names the declaration files in effect declare.
#[derive(Default)]
pub struct LibNames {
    /// Declared by `lib.dom`, `lib.webworker` and `lib.scripthost`: browser objects, absent on the server.
    pub host: HashSet<String>,
    /// Declared by the other `lib.*.d.ts` files: the language's own.
    pub language: HashSet<String>,
    /// Declared by `@types/node`.
    pub node: HashSet<String>,
}

fn declared(text: &str, into: &mut HashSet<String>, indented: bool) {
    static TOP: OnceLock<regex::Regex> = OnceLock::new();
    static ANY: OnceLock<regex::Regex> = OnceLock::new();
    let re = if indented {
        ANY.get_or_init(|| {
            regex::Regex::new(
                r"(?m)^\s*(?:declare\s+)?(?:var|let|const|function|class|namespace|enum)\s+([A-Za-z_$][\w$]*)",
            )
            .expect("a valid pattern")
        })
    } else {
        TOP.get_or_init(|| {
            regex::Regex::new(
                r"(?m)^declare\s+(?:var|let|const|function|class|abstract\s+class|namespace|enum)\s+([A-Za-z_$][\w$]*)",
            )
            .expect("a valid pattern")
        })
    };
    for c in re.captures_iter(text) {
        into.insert(c[1].to_string());
    }
}

fn up(from: &Path, sub: &str) -> Option<PathBuf> {
    let mut d = Some(from);
    while let Some(dir) = d {
        let c = dir.join("node_modules").join(sub);
        if c.exists() {
            return Some(c);
        }
        d = dir.parent();
    }
    None
}

fn lib_file_names(options: &Options) -> Vec<String> {
    match &options.lib {
        Some(list) => list
            .iter()
            .map(|n| format!("lib.{}.d.ts", n.to_ascii_lowercase()))
            .collect(),
        None => match options.target.as_deref().map(str::to_ascii_lowercase).as_deref() {
            None | Some("es5") => vec!["lib.d.ts".into()],
            Some("es2015") | Some("es6") => vec!["lib.es6.d.ts".into()],
            Some(t) => vec![format!("lib.{t}.full.d.ts")],
        },
    }
}

/// Where TypeScript's own declaration files and `@types/node` are, found from `dir` upward.
pub fn sources(dir: &Path) -> (Option<PathBuf>, Option<PathBuf>) {
    (up(dir, "typescript/lib"), up(dir, "@types/node"))
}

/// The names declared by the libraries `options` selects.
pub fn lib_names(options: &Options, ts_lib: Option<&Path>, node: Option<&Path>) -> LibNames {
    let mut names = LibNames::default();
    if !options.no_lib {
        if let Some(lib) = ts_lib {
            let mut todo = lib_file_names(options);
            let mut seen: HashSet<String> = HashSet::new();
            let refs = regex::Regex::new(r#"/// <reference lib="([^"]+)""#).expect("a valid pattern");
            while let Some(f) = todo.pop() {
                if !seen.insert(f.clone()) {
                    continue;
                }
                let Ok(text) = std::fs::read_to_string(lib.join(&f)) else {
                    continue;
                };
                let browser =
                    f.starts_with("lib.dom") || f.starts_with("lib.webworker") || f.starts_with("lib.scripthost");
                let into = if browser { &mut names.host } else { &mut names.language };
                declared(&text, into, false);
                for c in refs.captures_iter(&text) {
                    todo.push(format!("lib.{}.d.ts", c[1].to_ascii_lowercase()));
                }
            }
        }
    }
    // Every `@types` package is in effect unless `types` lists some.
    if options.types.as_ref().is_none_or(|t| t.iter().any(|x| x == "node")) {
        if let Some(Ok(rd)) = node.map(std::fs::read_dir) {
            for e in rd.flatten() {
                let p = e.path();
                if p.extension().is_some_and(|x| x == "ts") {
                    if let Ok(text) = std::fs::read_to_string(&p) {
                        declared(&text, &mut names.node, true);
                    }
                }
            }
        }
    }
    names
}
