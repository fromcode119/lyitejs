//! The build file: what `lyite build` is given, and the checks on it.
//!
//! The file is JSON; every path in it is relative to the file itself, and the paths of a [`BuildConfig`] are
//! absolute.
//!
//! ```json
//! {
//!   "tsconfig": "tsconfig.json",
//!   "projects": [{ "dir": "packages/ui", "tsconfig": "packages/ui/tsconfig.json" }],
//!   "entries": [{ "file": "src/page.tsx", "export": "Page" }],
//!   "out": "dist/program.json"
//! }
//! ```
//!
//! A prelude, translated once, offers modules to the programs built against it: `expose` lists
//! `{ "specifier", "from" }` pairs in the prelude, and `link` names the prelude's program in the one built
//! against it.

use serde_json::Value;
use std::fmt;
use std::path::{Component, Path, PathBuf};

/// A build file read and checked; every path in it is absolute.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BuildConfig {
    /// The tsconfig that governs the whole program.
    pub tsconfig: PathBuf,
    /// Packages with path aliases of their own: a file inside one resolves its imports with that tsconfig.
    pub projects: Vec<Project>,
    /// What paths in the program are relative to; the tsconfig's directory when the file does not say.
    pub root: Option<PathBuf>,
    pub entries: Vec<Entry>,
    /// Where the program is written.
    pub out: PathBuf,
    /// The modules this program, as a prelude, offers to the programs built against it.
    pub expose: Vec<Expose>,
    /// The prelude this program is built against.
    pub link: Option<PathBuf>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Project {
    pub dir: PathBuf,
    pub tsconfig: PathBuf,
}

/// An entry is called by the name of its export; `as_name` calls it by another.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub file: PathBuf,
    pub export: String,
    pub as_name: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Expose {
    pub specifier: String,
    pub from: PathBuf,
}

/// Why a build file cannot be used: the file, and what is wrong with it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConfigError {
    pub file: PathBuf,
    pub what: String,
}

impl fmt::Display for ConfigError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.file.display(), self.what)
    }
}

impl std::error::Error for ConfigError {}

/// `path` made absolute against `dir` and normalised (`.` and `..` resolved without touching the disk), as
/// Node's `path.resolve` does.
pub fn resolve(dir: &Path, path: &str) -> PathBuf {
    let joined = if Path::new(path).is_absolute() {
        PathBuf::from(path)
    } else {
        dir.join(path)
    };
    let mut out = PathBuf::new();
    for part in joined.components() {
        match part {
            Component::ParentDir => {
                out.pop();
            }
            Component::CurDir => {}
            other => out.push(other.as_os_str()),
        }
    }
    out
}

/// Reads and checks a build file.
pub fn read_build_file(file: &Path) -> Result<BuildConfig, ConfigError> {
    let fail = |what: String| ConfigError {
        file: file.to_path_buf(),
        what,
    };
    let text = std::fs::read_to_string(file).map_err(|e| fail(e.to_string()))?;
    let raw: Value = serde_json::from_str(&text).map_err(|e| fail(e.to_string()))?;
    let absolute = std::path::absolute(file).map_err(|e| fail(e.to_string()))?;
    parse_build_file(&raw, absolute.parent().unwrap_or(Path::new("/")), file)
}

/// A build file's JSON, checked; `dir` is where its relative paths start and `file` names it in an error.
pub fn parse_build_file(raw: &Value, dir: &Path, file: &Path) -> Result<BuildConfig, ConfigError> {
    let fail = |what: String| ConfigError {
        file: file.to_path_buf(),
        what,
    };
    let at = |v: Option<&Value>, field: &str| -> Result<PathBuf, ConfigError> {
        match v.and_then(Value::as_str) {
            Some(p) if !p.is_empty() => Ok(resolve(dir, p)),
            _ => Err(fail(format!("\"{field}\" must be a path"))),
        }
    };
    let list = |name: &str| -> Result<Option<&Vec<Value>>, ConfigError> {
        match raw.get(name) {
            None | Some(Value::Null) => Ok(None),
            Some(Value::Array(a)) => Ok(Some(a)),
            Some(_) => Err(fail(format!("\"{name}\" must be a list"))),
        }
    };
    let expose_list = list("expose")?;
    let entries_list = list("entries")?;
    // `entries` must be a list; it may be empty only for a prelude, which offers modules and runs none.
    let Some(entries_list) = entries_list else {
        return Err(fail("\"entries\" must list at least one entry".into()));
    };
    if entries_list.is_empty() && expose_list.is_none_or(|e| e.is_empty()) {
        return Err(fail("\"entries\" must list at least one entry".into()));
    }
    let projects = list("projects")?
        .map(|ps| {
            ps.iter()
                .enumerate()
                .map(|(i, p)| {
                    Ok(Project {
                        dir: at(p.get("dir"), &format!("projects[{i}].dir"))?,
                        tsconfig: at(p.get("tsconfig"), &format!("projects[{i}].tsconfig"))?,
                    })
                })
                .collect::<Result<Vec<_>, ConfigError>>()
        })
        .transpose()?
        .unwrap_or_default();
    let entries = entries_list
        .iter()
        .enumerate()
        .map(|(i, e)| {
            let export = match e.get("export").and_then(Value::as_str) {
                Some(x) if !x.is_empty() => x.to_string(),
                _ => return Err(fail(format!("entries[{i}].export must name an export"))),
            };
            let as_name = match e.get("as") {
                None | Some(Value::Null) => None,
                Some(Value::String(s)) if !s.is_empty() => Some(s.clone()),
                Some(_) => return Err(fail(format!("entries[{i}].as must be a name"))),
            };
            Ok(Entry {
                file: at(e.get("file"), &format!("entries[{i}].file"))?,
                export,
                as_name,
            })
        })
        .collect::<Result<Vec<_>, ConfigError>>()?;
    let expose = expose_list
        .into_iter()
        .flatten()
        .enumerate()
        .map(|(i, x)| {
            let specifier = match x.get("specifier").and_then(Value::as_str) {
                Some(s) if !s.is_empty() => s.to_string(),
                _ => return Err(fail(format!("expose[{i}].specifier must name a module"))),
            };
            Ok(Expose {
                specifier,
                from: at(x.get("from"), &format!("expose[{i}].from"))?,
            })
        })
        .collect::<Result<Vec<_>, ConfigError>>()?;
    Ok(BuildConfig {
        tsconfig: at(raw.get("tsconfig"), "tsconfig")?,
        projects,
        root: raw
            .get("root")
            .filter(|v| !v.is_null())
            .map(|v| at(Some(v), "root"))
            .transpose()?,
        entries,
        out: at(raw.get("out"), "out")?,
        expose,
        link: raw
            .get("link")
            .filter(|v| !v.is_null())
            .map(|v| at(Some(v), "link"))
            .transpose()?,
    })
}
