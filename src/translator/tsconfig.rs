//! `tsconfig.json`: the options that decide how an app's imports resolve and how its classes are made, and the
//! files it names. Read as TypeScript reads one: comments and trailing commas allowed, `extends` followed, a path
//! option relative to the file that wrote it.

use serde_json::Value;
use std::path::{Path, PathBuf};

use super::config::resolve;

#[derive(Clone, Debug, Default)]
pub struct Options {
    /// `baseUrl`, absolute.
    pub base_url: Option<PathBuf>,
    /// `paths`: each pattern and its targets, in the order written.
    pub paths: Vec<(String, Vec<String>)>,
    /// What the `paths` targets are relative to when there is no `baseUrl`: the directory of the file that wrote
    /// `paths`.
    pub paths_base: Option<PathBuf>,
    pub target: Option<String>,
    pub use_define_for_class_fields: Option<bool>,
    pub experimental_decorators: bool,
    pub module_resolution: Option<String>,
    pub no_lib: bool,
    pub lib: Option<Vec<String>>,
    pub types: Option<Vec<String>>,
}

impl Options {
    /// `useDefineForClassFields`, which TypeScript defaults on for a target of ES2022 or newer.
    pub fn define_class_fields(&self) -> bool {
        self.use_define_for_class_fields.unwrap_or_else(|| {
            matches!(
                self.target.as_deref().map(str::to_ascii_lowercase).as_deref(),
                Some("es2022" | "es2023" | "es2024" | "es2025" | "esnext" | "latest")
            )
        })
    }
}

#[derive(Clone, Debug, Default)]
pub struct Config {
    pub options: Options,
    /// The files the config names: `files`, and what `include` matches less `exclude`.
    pub file_names: Vec<PathBuf>,
}

/// JSON with comments and trailing commas, as `tsconfig.json` is written.
pub fn parse_jsonc(text: &str) -> Result<Value, String> {
    let bytes: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    while i < bytes.len() {
        let c = bytes[i];
        if c == '"' {
            out.push(c);
            i += 1;
            while i < bytes.len() {
                out.push(bytes[i]);
                if bytes[i] == '\\' && i + 1 < bytes.len() {
                    i += 1;
                    out.push(bytes[i]);
                } else if bytes[i] == '"' {
                    break;
                }
                i += 1;
            }
            i += 1;
        } else if c == '/' && bytes.get(i + 1) == Some(&'/') {
            while i < bytes.len() && bytes[i] != '\n' {
                i += 1;
            }
        } else if c == '/' && bytes.get(i + 1) == Some(&'*') {
            i += 2;
            while i + 1 < bytes.len() && !(bytes[i] == '*' && bytes[i + 1] == '/') {
                i += 1;
            }
            i += 2;
        } else {
            out.push(c);
            i += 1;
        }
    }
    // A trailing comma: a comma followed only by space and a closing bracket.
    let chars: Vec<char> = out.chars().collect();
    let mut cleaned = String::with_capacity(chars.len());
    let mut in_string = false;
    let mut k = 0;
    while k < chars.len() {
        let c = chars[k];
        if in_string {
            cleaned.push(c);
            if c == '\\' && k + 1 < chars.len() {
                k += 1;
                cleaned.push(chars[k]);
            } else if c == '"' {
                in_string = false;
            }
        } else if c == '"' {
            in_string = true;
            cleaned.push(c);
        } else if c == ',' {
            let mut j = k + 1;
            while j < chars.len() && chars[j].is_whitespace() {
                j += 1;
            }
            if !matches!(chars.get(j), Some('}' | ']')) {
                cleaned.push(c);
            }
        } else {
            cleaned.push(c);
        }
        k += 1;
    }
    serde_json::from_str(&cleaned).map_err(|e| e.to_string())
}

struct Raw {
    options: serde_json::Map<String, Value>,
    /// Which directory a path option is relative to: the one of the file that wrote it.
    base_url: Option<PathBuf>,
    paths_base: Option<PathBuf>,
    files: Option<(Vec<String>, PathBuf)>,
    include: Option<(Vec<String>, PathBuf)>,
    exclude: Option<(Vec<String>, PathBuf)>,
}

fn strings(v: &Value) -> Option<Vec<String>> {
    v.as_array()
        .map(|a| a.iter().filter_map(|x| x.as_str().map(str::to_string)).collect())
}

fn read_raw(file: &Path, depth: u32) -> Result<Raw, String> {
    let text = std::fs::read_to_string(file).map_err(|e| format!("{}: {e}", file.display()))?;
    let json = parse_jsonc(&text).map_err(|e| format!("{}: {e}", file.display()))?;
    let dir = file.parent().unwrap_or(Path::new("/")).to_path_buf();
    let mut raw = Raw {
        options: Default::default(),
        base_url: None,
        paths_base: None,
        files: None,
        include: None,
        exclude: None,
    };
    if depth < 16 {
        let extends: Vec<String> = match json.get("extends") {
            Some(Value::String(s)) => vec![s.clone()],
            Some(Value::Array(a)) => a.iter().filter_map(|x| x.as_str().map(str::to_string)).collect(),
            _ => vec![],
        };
        for e in extends {
            let parent = extended(&dir, &e).ok_or_else(|| format!("{}: cannot extend {e}", file.display()))?;
            let base = read_raw(&parent, depth + 1)?;
            for (k, v) in base.options {
                raw.options.insert(k, v);
            }
            raw.base_url = base.base_url.or(raw.base_url);
            raw.paths_base = base.paths_base.or(raw.paths_base);
            raw.files = base.files.or(raw.files);
            raw.include = base.include.or(raw.include);
            raw.exclude = base.exclude.or(raw.exclude);
        }
    }
    if let Some(Value::Object(own)) = json.get("compilerOptions") {
        for (k, v) in own {
            raw.options.insert(k.clone(), v.clone());
        }
        if let Some(b) = own.get("baseUrl").and_then(Value::as_str) {
            raw.base_url = Some(resolve(&dir, b));
        }
        if own.contains_key("paths") {
            raw.paths_base = Some(dir.clone());
        }
    }
    if let Some(v) = json.get("files").and_then(strings) {
        raw.files = Some((v, dir.clone()));
    }
    if let Some(v) = json.get("include").and_then(strings) {
        raw.include = Some((v, dir.clone()));
    }
    if let Some(v) = json.get("exclude").and_then(strings) {
        raw.exclude = Some((v, dir));
    }
    Ok(raw)
}

/// The config a relative `extends` or a package's names.
fn extended(dir: &Path, spec: &str) -> Option<PathBuf> {
    let with_ext = |p: PathBuf| -> Option<PathBuf> {
        if p.is_file() {
            return Some(p);
        }
        let json = PathBuf::from(format!("{}.json", p.display()));
        if json.is_file() {
            return Some(json);
        }
        let inside = p.join("tsconfig.json");
        inside.is_file().then_some(inside)
    };
    if spec.starts_with('.') || Path::new(spec).is_absolute() {
        return with_ext(resolve(dir, spec));
    }
    let mut d = Some(dir);
    while let Some(here) = d {
        if let Some(found) = with_ext(here.join("node_modules").join(spec)) {
            return Some(found);
        }
        d = here.parent();
    }
    None
}

/// Reads a tsconfig as TypeScript does and lists the files it names.
pub fn read(file: &Path) -> Result<Config, String> {
    let raw = read_raw(file, 0)?;
    let dir = file.parent().unwrap_or(Path::new("/"));
    let o = &raw.options;
    let boolean = |k: &str| o.get(k).and_then(Value::as_bool);
    let mut options = Options {
        base_url: raw.base_url.clone(),
        paths: Vec::new(),
        paths_base: raw.paths_base.clone(),
        target: o.get("target").and_then(Value::as_str).map(str::to_string),
        use_define_for_class_fields: boolean("useDefineForClassFields"),
        experimental_decorators: boolean("experimentalDecorators").unwrap_or(false),
        module_resolution: o.get("moduleResolution").and_then(Value::as_str).map(str::to_string),
        no_lib: boolean("noLib").unwrap_or(false),
        lib: o.get("lib").and_then(strings),
        types: o.get("types").and_then(strings),
    };
    if let Some(Value::Object(paths)) = o.get("paths") {
        for (k, v) in paths {
            options.paths.push((k.clone(), strings(v).unwrap_or_default()));
        }
    }
    let allow_js = boolean("allowJs").unwrap_or(false);
    let mut names: Vec<PathBuf> = Vec::new();
    let add = |p: PathBuf, names: &mut Vec<PathBuf>| {
        if !names.contains(&p) {
            names.push(p);
        }
    };
    if let Some((files, base)) = &raw.files {
        for f in files {
            add(resolve(base, f), &mut names);
        }
    }
    let default_include = raw.files.is_none();
    let include: Vec<(String, PathBuf)> = match &raw.include {
        Some((list, base)) => list.iter().map(|p| (p.clone(), base.clone())).collect(),
        None if default_include => vec![("**/*".to_string(), dir.to_path_buf())],
        None => vec![],
    };
    let mut exclude: Vec<(String, PathBuf)> = match &raw.exclude {
        Some((list, base)) => list.iter().map(|p| (p.clone(), base.clone())).collect(),
        None => ["node_modules", "bower_components", "jspm_packages"]
            .iter()
            .map(|p| (p.to_string(), dir.to_path_buf()))
            .collect(),
    };
    if let Some(out) = o.get("outDir").and_then(Value::as_str) {
        exclude.push((out.to_string(), dir.to_path_buf()));
    }
    for (pattern, base) in &include {
        let mut found = Vec::new();
        glob_walk(&resolve(base, pattern), allow_js, &mut found);
        for f in found {
            if !exclude.iter().any(|(p, b)| excluded(&f, &resolve(b, p))) {
                add(f, &mut names);
            }
        }
    }
    Ok(Config {
        options,
        file_names: names,
    })
}

fn is_source(p: &Path, allow_js: bool, explicit_json: bool) -> bool {
    let n = p.file_name().and_then(|n| n.to_str()).unwrap_or("");
    let ts = [".ts", ".tsx", ".mts", ".cts"].iter().any(|e| n.ends_with(e));
    let js = allow_js && [".js", ".jsx", ".mjs", ".cjs"].iter().any(|e| n.ends_with(e));
    ts || js || (explicit_json && n.ends_with(".json"))
}

/// Whether a file is under an excluded path (or is it).
fn excluded(file: &Path, pattern: &Path) -> bool {
    let p = pattern.to_string_lossy();
    if p.contains('*') {
        return glob_match(&p, &file.to_string_lossy(), true);
    }
    file.starts_with(pattern)
}

/// The files a pattern names: a file, a directory (everything under it), or a wildcard path.
fn glob_walk(pattern: &Path, allow_js: bool, out: &mut Vec<PathBuf>) {
    let text = pattern.to_string_lossy().to_string();
    let explicit_json = text.ends_with(".json");
    if !text.contains('*') && !text.contains('?') {
        if pattern.is_file() {
            out.push(pattern.to_path_buf());
        } else if pattern.is_dir() {
            walk_dir(pattern, &|p| is_source(p, allow_js, false), &mut |p| out.push(p));
        }
        return;
    }
    // The directory the wildcard starts under.
    let first = text.find(['*', '?']).unwrap_or(text.len());
    let root = Path::new(&text[..first])
        .parent()
        .unwrap_or(Path::new("/"))
        .to_path_buf();
    let full = if text.ends_with("**") {
        format!("{text}/*")
    } else {
        text.clone()
    };
    walk_dir(
        &root,
        &|p| is_source(p, allow_js, explicit_json) && glob_match(&full, &p.to_string_lossy(), false),
        &mut |p| out.push(p),
    );
}

fn walk_dir(dir: &Path, want: &dyn Fn(&Path) -> bool, out: &mut dyn FnMut(PathBuf)) {
    let Ok(read) = std::fs::read_dir(dir) else { return };
    let mut entries: Vec<_> = read.flatten().collect();
    entries.sort_by_key(|e| e.file_name());
    let mut dirs = Vec::new();
    for e in entries {
        let p = e.path();
        let Ok(t) = e.file_type() else { continue };
        let name = e.file_name();
        let name = name.to_string_lossy();
        if t.is_dir() {
            if name != "node_modules" && name != "bower_components" && name != "jspm_packages" {
                dirs.push(p);
            }
        } else if want(&p) {
            out(p);
        }
    }
    for d in dirs {
        walk_dir(&d, want, out);
    }
}

/// `*` (not `/`), `?`, and `**/` (any directories) as TypeScript's include patterns have them. With `prefix`,
/// the pattern also matches anything below a match.
fn glob_match(pattern: &str, text: &str, prefix: bool) -> bool {
    fn go(p: &[u8], t: &[u8], prefix: bool) -> bool {
        match p.first() {
            None => t.is_empty() || (prefix && t[0] == b'/'),
            Some(b'*') if p.starts_with(b"**/") => {
                go(&p[3..], t, prefix)
                    || (!t.is_empty()
                        && t.iter()
                            .position(|c| *c == b'/')
                            .is_some_and(|i| go(p, &t[i + 1..], prefix)))
            }
            Some(b'*') => {
                let rest = &p[1..];
                (0..=t.len())
                    .take_while(|i| *i == 0 || t[*i - 1] != b'/')
                    .any(|i| go(rest, &t[i..], prefix))
            }
            Some(b'?') => !t.is_empty() && t[0] != b'/' && go(&p[1..], &t[1..], prefix),
            Some(c) => t.first() == Some(c) && go(&p[1..], &t[1..], prefix),
        }
    }
    go(pattern.as_bytes(), text.as_bytes(), prefix)
}
