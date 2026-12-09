//! `lyite build`: the translation as a whole, and the program it writes.

use indexmap::IndexMap;
use oxc_span::Span;
use serde_json::{Map, Value};
use std::collections::{HashSet, VecDeque};
use std::fmt;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::Instant;

use super::config::{read_build_file, BuildConfig};
use super::ctx::{Link, Out, Packed, Translator};
use super::json;
use super::modules::Sym;
use super::packed;
use super::resolve::{is_declaration, resolve_module};
use super::store::{File, Store};
use super::tsconfig;

/// Data this large (UTF-16 units) is written to a file of its own beside the program.
const DATA_FILE_UNITS: usize = 16 * 1024;

/// What a build made.
#[derive(Debug, Clone)]
pub struct Built {
    /// Where the program was written.
    pub out: PathBuf,
    pub entries: Vec<String>,
    pub declarations: usize,
    pub modules: usize,
    /// What could not be translated, each with its file and line.
    pub problems: Vec<String>,
    pub ms: f64,
}

#[derive(Debug, Clone)]
pub struct BuildError(pub String);

impl fmt::Display for BuildError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for BuildError {}

fn fail<T>(what: impl Into<String>) -> Result<T, BuildError> {
    Err(BuildError(what.into()))
}

/// Reads a build file and builds what it describes.
pub fn build_file(file: &Path) -> Result<Built, BuildError> {
    let config = read_build_file(file).map_err(|e| BuildError(e.to_string()))?;
    build(&config)
}

/// Translates the app a build config describes and writes its program.
pub fn build(config: &BuildConfig) -> Result<Built, BuildError> {
    let started = Instant::now();
    let link = match &config.link {
        Some(f) => Some(read_link(f)?),
        None => None,
    };
    // What is translated is kept beside the output as it is made, and read back as the program is written.
    if let Some(parent) = config.out.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let _spill = packed::SpillGuard::begin(&config.out.with_extension("spill"));
    let t = translate(config, link)?;
    write_program(config, &t.out)?;
    Ok(Built {
        out: config.out.clone(),
        entries: t.out.entries.keys().cloned().collect(),
        declarations: t.out.globals.len(),
        modules: t.out.modules.len(),
        problems: t.out.problems.clone(),
        ms: started.elapsed().as_secs_f64() * 1000.0,
    })
}

// ---- the prelude a program is built against --------------------------------------------------------------------

/// What a program built against a prelude needs from it: three of its fields, read without the rest.
fn read_link(file: &Path) -> Result<Link, BuildError> {
    let bytes = std::fs::read(file).map_err(|e| BuildError(format!("{}: {e}", file.display())))?;
    let found = top_level_fields(&bytes, &["exposed", "exposedBoot", "modules"])
        .map_err(|e| BuildError(format!("{}: {e}", file.display())))?;
    let Some(Value::Object(exposed)) = found.get("exposed") else {
        return fail(format!("{}: not a prelude, it exposes nothing", file.display()));
    };
    let exposed: IndexMap<String, String> = exposed
        .iter()
        .map(|(k, v)| (k.clone(), v.as_str().unwrap_or("").to_string()))
        .collect();
    let exposed_boot = match found.get("exposedBoot") {
        Some(Value::Array(a)) => a.iter().filter_map(|v| v.as_str().map(str::to_string)).collect(),
        _ => Vec::new(),
    };
    let modules = match found.get("modules") {
        Some(Value::Object(m)) => m.clone(),
        _ => Map::new(),
    };
    Ok(Link {
        exposed,
        exposed_boot,
        modules,
    })
}

/// The named fields of the JSON object in `text`, each parsed on its own; the others are skipped unparsed.
pub fn top_level_fields(text: &[u8], names: &[&str]) -> Result<Map<String, Value>, String> {
    let mut out = Map::new();
    let mut i = text.iter().position(|b| *b == b'{').map_or(0, |p| p + 1);
    let skip_space = |i: &mut usize| {
        while *i < text.len() && text[*i].is_ascii_whitespace() {
            *i += 1;
        }
    };
    let string_end = |at: usize| -> Result<usize, String> {
        let mut k = at + 1;
        while k < text.len() {
            match text[k] {
                b'\\' => k += 1,
                b'"' => return Ok(k + 1),
                _ => {}
            }
            k += 1;
        }
        Err("unterminated string".into())
    };
    let value_end = |at: usize| -> Result<usize, String> {
        if text[at] == b'"' {
            return string_end(at);
        }
        if text[at] != b'{' && text[at] != b'[' {
            let mut k = at;
            while k < text.len() && !matches!(text[k], b',' | b'}' | b']') && !text[k].is_ascii_whitespace() {
                k += 1;
            }
            return Ok(k);
        }
        let mut depth = 0usize;
        let mut k = at;
        while k < text.len() {
            match text[k] {
                b'"' => k = string_end(k)? - 1,
                b'{' | b'[' => depth += 1,
                b'}' | b']' => {
                    depth -= 1;
                    if depth == 0 {
                        return Ok(k + 1);
                    }
                }
                _ => {}
            }
            k += 1;
        }
        Err("unterminated value".into())
    };
    loop {
        skip_space(&mut i);
        if i >= text.len() || text[i] == b'}' {
            return Ok(out);
        }
        let key_end = string_end(i)?;
        let key: String = serde_json::from_slice(&text[i..key_end]).map_err(|e| e.to_string())?;
        i = key_end;
        skip_space(&mut i);
        i += 1;
        skip_space(&mut i);
        let end = value_end(i)?;
        if names.contains(&key.as_str()) {
            out.insert(key, serde_json::from_slice(&text[i..end]).map_err(|e| e.to_string())?);
        }
        i = end;
        skip_space(&mut i);
        if i < text.len() && text[i] == b',' {
            i += 1;
        }
    }
}

// ---- the translation -------------------------------------------------------------------------------------------

fn read_options(file: &Path) -> Result<tsconfig::Config, BuildError> {
    tsconfig::read(file).map_err(BuildError)
}

pub fn translate(config: &BuildConfig, link: Option<Link>) -> Result<Translator, BuildError> {
    let main = read_options(&config.tsconfig)?;
    let mut projects: Vec<(PathBuf, tsconfig::Config)> = Vec::new();
    for p in &config.projects {
        projects.push((p.dir.clone(), read_options(&p.tsconfig)?));
    }
    projects.sort_by_key(|(d, _)| std::cmp::Reverse(d.as_os_str().len()));
    let root = config
        .root
        .clone()
        .unwrap_or_else(|| config.tsconfig.parent().unwrap_or(Path::new("/")).to_path_buf());

    // What the prelude exposes, resolved from the file named with it.
    let mut expose_files: Vec<(String, PathBuf)> = Vec::new();
    for x in &config.expose {
        let opts = projects
            .iter()
            .find(|(d, _)| x.from.starts_with(d))
            .map_or(&main.options, |(_, c)| &c.options);
        match resolve_module(&x.specifier, &x.from, opts, true, true) {
            Some(r) if !is_declaration(&r.path) => expose_files.push((x.specifier.clone(), r.path)),
            _ => {
                return fail(format!(
                    "cannot expose {}: it does not resolve to code from {}",
                    x.specifier,
                    x.from.display()
                ))
            }
        }
    }
    let mut roots: Vec<PathBuf> = Vec::new();
    let mut add_root = |p: PathBuf| {
        if !roots.contains(&p) {
            roots.push(p);
        }
    };
    for f in &main.file_names {
        add_root(f.clone());
    }
    for (_, c) in &projects {
        for f in &c.file_names {
            add_root(f.clone());
        }
    }
    for e in &config.entries {
        add_root(e.file.clone());
    }
    for (_, f) in &expose_files {
        add_root(f.clone());
    }

    let mut store = Store::new(&root);
    let Some(first) = roots.iter().find_map(|r| store.load(r)) else {
        return fail("the program has no files");
    };
    let mut t = Translator {
        cfg: config.clone(),
        root: root.clone(),
        options: main.options.clone(),
        projects: projects.iter().map(|(d, c)| (d.clone(), c.options.clone())).collect(),
        store,
        link,
        out: Out::new(),
        queue: VecDeque::new(),
        queued: HashSet::new(),
        translated: Default::default(),
        library_known: Default::default(),
        program: HashSet::new(),
        moved_vars: HashSet::new(),
        source_index: Default::default(),
        shipped: HashSet::new(),
        cur: first,
        errors_reported: HashSet::new(),
        probe: false,
        used: None,
        aliases: Default::default(),
        libs: Default::default(),
    };
    t.build_program(roots);

    for e in &config.entries {
        let Some(sf) = t.program.contains(&e.file).then(|| t.store.load(&e.file)).flatten() else {
            return fail(format!("not in the TypeScript program: {}", e.file.display()));
        };
        let Some(sym) = t.export_sym(sf, &e.export, 0) else {
            return fail(format!("{} does not export {}", e.file.display(), e.export));
        };
        let called = e.as_name.clone().unwrap_or_else(|| e.export.clone());
        if t.out.entries.contains_key(&called) {
            return fail(format!("two entries are called {called}"));
        }
        let Sym::Decl(decl) = sym else {
            return fail(format!("{} does not export {}", e.file.display(), e.export));
        };
        t.cur = sf;
        let id = t.id_of(decl);
        t.out.entries.insert(called.clone(), Value::String(id));
        let order = t.boot_order(&e.file);
        for f in &order {
            t.effects_of(f);
        }
        // What the prelude runs first, then this program's own modules.
        let mut boot: Vec<String> = t.link.as_ref().map_or(Vec::new(), |l| l.exposed_boot.clone());
        for f in &order {
            let id = t.rel(f);
            if t.out.effects.get(&id).is_some_and(|l| !l.is_empty_list()) {
                boot.push(id);
            }
        }
        t.out.boot.insert(called, boot);
    }
    if !expose_files.is_empty() {
        t.out.exposed = Some(IndexMap::new());
        t.out.touch("exposed");
        let mut boot: Vec<String> = Vec::new();
        for (spec, file) in &expose_files {
            let ns = t.ns_of(file, Span::new(0, 0));
            if ns["k"] != "ns" {
                return fail(format!(
                    "cannot expose {spec}: {} is not a module of the program",
                    file.display()
                ));
            }
            let id = ns["id"].as_str().unwrap_or("").to_string();
            if let Some(x) = &mut t.out.exposed {
                x.insert(spec.clone(), id);
            }
            let order = t.boot_order(file);
            for f in &order {
                t.effects_of(f);
            }
            for f in &order {
                let id = t.rel(f);
                if t.out.effects.get(&id).is_some_and(|l| !l.is_empty_list()) && !boot.contains(&id) {
                    boot.push(id);
                }
            }
        }
        t.out.exposed_boot = Some(boot);
        t.out.touch("exposedBoot");
    }
    t.drain();
    // A library's modules run their top-level statements when imported, like the app's own: every library file the
    // program reached, dependencies first; translating their statements may reach more.
    let mut lib_order: Vec<String> = Vec::new();
    let mut lib_seen: HashSet<PathBuf> = HashSet::new();
    let mut before = usize::MAX;
    while before != lib_seen.len() || !t.queue.is_empty() {
        before = lib_seen.len();
        let files: Vec<PathBuf> = t.library_known.keys().cloned().collect();
        for f in files {
            t.visit_lib(&f, &mut lib_seen, &mut lib_order);
        }
        t.drain();
    }
    t.report_early_errors();
    let lib_boot: Vec<String> = lib_order
        .into_iter()
        .filter(|id| t.out.effects.get(id).is_some_and(|l| !l.is_empty_list()))
        .collect();
    if !lib_boot.is_empty() {
        let prelude: HashSet<String> = t
            .link
            .as_ref()
            .map_or(HashSet::new(), |l| l.exposed_boot.iter().cloned().collect());
        for (_, list) in t.out.boot.iter_mut() {
            let mut next: Vec<String> = list.iter().filter(|id| prelude.contains(*id)).cloned().collect();
            next.extend(lib_boot.iter().filter(|id| !prelude.contains(*id)).cloned());
            next.extend(list.iter().filter(|id| !prelude.contains(*id)).cloned());
            *list = next;
        }
        if let Some(eb) = &mut t.out.exposed_boot {
            let mut next: Vec<String> = lib_boot.iter().filter(|id| !eb.contains(id)).cloned().collect();
            next.extend(eb.iter().cloned());
            *eb = next;
        }
    }
    Ok(t)
}

impl Translator {
    /// Translates what is queued.
    pub fn drain(&mut self) {
        while let Some(item) = self.queue.pop_front() {
            self.top(&item.id, item.decl);
        }
    }

    /// A program that is not valid JavaScript is refused: every syntax error in a file the translation read.
    fn report_early_errors(&mut self) {
        let ids: Vec<usize> = self.translated.iter().copied().collect();
        for id in ids {
            let f: &'static File = self.store.get(id);
            if f.is_declaration {
                continue;
            }
            self.cur = f;
            for e in f.parsed.errors.iter() {
                let mut end = (e.at + e.len.max(1)).min(f.text.len() as u32);
                while !f.text.is_char_boundary(end as usize) {
                    end += 1;
                }
                let line = f.line_of(e.at);
                let text = self.snippet(Span::new(e.at, end));
                self.out.problems.push(format!(
                    "{}:{} invalid JavaScript, {}: {}",
                    f.rel, line, e.message, text
                ));
            }
        }
    }
}

// ---- writing the program ---------------------------------------------------------------------------------------

struct Data {
    dir: PathBuf,
    n: usize,
}

impl Data {
    fn base(&self) -> String {
        self.dir
            .file_name()
            .map_or(String::new(), |n| n.to_string_lossy().to_string())
    }

    fn write(&mut self, j: &str) -> Result<String, BuildError> {
        if self.n == 0 {
            std::fs::create_dir_all(&self.dir).map_err(|e| BuildError(e.to_string()))?;
        }
        let file = format!("{}.json", self.n);
        self.n += 1;
        std::fs::write(self.dir.join(&file), j).map_err(|e| BuildError(e.to_string()))?;
        Ok(format!("{}/{}", self.base(), file))
    }
}

/// `JSON.stringify` with each large data literal moved to a file of its own, numbered in the order the text reaches it.
/// A map of finished pieces as one JSON object, each piece read back and written before the next is read.
fn emit_packed(
    map: &indexmap::IndexMap<String, Packed>,
    out: &mut String,
    data: &mut Data,
    w: &mut std::io::BufWriter<std::fs::File>,
) -> Result<(), BuildError> {
    let io = |e: std::io::Error| BuildError(format!("program: {e}"));
    let keys: Map<String, Value> = map.keys().map(|k| (k.clone(), Value::Null)).collect();
    out.push('{');
    for (i, k) in json::js_key_order(&keys).into_iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        json::string(k, out);
        out.push(':');
        emit(&map[k.as_str()].value(), out, data)?;
        if out.len() >= 1 << 17 {
            w.write_all(out.as_bytes()).map_err(io)?;
            out.clear();
        }
    }
    out.push('}');
    Ok(())
}

fn emit(v: &Value, out: &mut String, data: &mut Data) -> Result<(), BuildError> {
    match v {
        Value::Array(a) => {
            out.push('[');
            for (i, x) in a.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                emit(x, out, data)?;
            }
            out.push(']');
        }
        Value::Object(m) => {
            if m.get("k").and_then(Value::as_str) == Some("lit") {
                if let Some(Value::String(j)) = m.get("j") {
                    if j.encode_utf16().count() >= DATA_FILE_UNITS {
                        let file = data.write(j)?;
                        out.push_str("{\"k\":\"lit\",\"file\":");
                        json::string(&file, out);
                        out.push('}');
                        return Ok(());
                    }
                }
            }
            out.push('{');
            for (i, k) in json::js_key_order(m).into_iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                json::string(k, out);
                out.push(':');
                emit(&m[k], out, data)?;
            }
            out.push('}');
        }
        other => json::write(other, out),
    }
    Ok(())
}

fn write_program(config: &BuildConfig, out: &Out) -> Result<(), BuildError> {
    let io = |e: std::io::Error| BuildError(format!("{}: {e}", config.out.display()));
    let parent = config.out.parent().unwrap_or(Path::new("/"));
    let stem = config
        .out
        .file_stem()
        .map_or(String::new(), |s| s.to_string_lossy().to_string());
    let dir = parent.join(format!("{stem}.data"));
    std::fs::create_dir_all(parent).map_err(io)?;
    let _ = std::fs::remove_dir_all(&dir);
    let mut data = Data { dir: dir.clone(), n: 0 };
    let base = data.base();

    // Files the modules read beside themselves, under `<program>.data/files/` at their path from the root.
    let mut files_dir: Option<String> = None;
    if let Some(files) = &out.files {
        if !files.is_empty() {
            let to_root = dir.join("files");
            for (rel, abs) in files {
                let mut to = to_root.clone();
                for part in rel.split('/') {
                    to.push(part);
                }
                std::fs::create_dir_all(to.parent().unwrap_or(&to_root)).map_err(io)?;
                std::fs::copy(abs, &to).map_err(io)?;
            }
            files_dir = Some(format!("{base}/files"));
        }
    }
    // The module texts `Function.prototype.toString` reads, each in a file of its own.
    let mut sources: Option<Value> = None;
    if let Some(list) = &out.sources {
        if !list.is_empty() {
            let src_dir = dir.join("src");
            std::fs::create_dir_all(&src_dir).map_err(io)?;
            let mut v = Vec::new();
            for (n, text) in list.iter().enumerate() {
                std::fs::write(src_dir.join(format!("{n}.js")), text).map_err(io)?;
                v.push(serde_json::json!({"file": format!("{base}/src/{n}.js")}));
            }
            sources = Some(Value::Array(v));
        }
    }

    let file = std::fs::File::create(&config.out).map_err(io)?;
    let mut w = std::io::BufWriter::with_capacity(1 << 17, file);
    let mut buf = String::new();
    let flush = |buf: &mut String, w: &mut std::io::BufWriter<std::fs::File>, force: bool| -> Result<(), BuildError> {
        if force || buf.len() >= 1 << 17 {
            w.write_all(buf.as_bytes()).map_err(io)?;
            buf.clear();
        }
        Ok(())
    };
    buf.push('{');
    let field = |buf: &mut String, first: &mut bool, key: &str| {
        if !*first {
            buf.push(',');
        }
        *first = false;
        json::string(key, buf);
        buf.push(':');
    };
    let mut first = true;
    field(&mut buf, &mut first, "version");
    buf.push('1');
    field(&mut buf, &mut first, "entries");
    emit(&Value::Object(out.entries.clone()), &mut buf, &mut data)?;
    field(&mut buf, &mut first, "globals");
    buf.push('{');
    for (i, (id, g)) in out.globals.iter().enumerate() {
        if i > 0 {
            buf.push(',');
        }
        json::string(id, &mut buf);
        buf.push(':');
        emit(&g.value(), &mut buf, &mut data)?;
        flush(&mut buf, &mut w, false)?;
    }
    buf.push('}');
    field(&mut buf, &mut first, "modules");
    emit_packed(&out.modules, &mut buf, &mut data, &mut w)?;
    field(&mut buf, &mut first, "inits");
    emit_packed(&out.inits, &mut buf, &mut data, &mut w)?;
    field(&mut buf, &mut first, "effects");
    emit_packed(&out.effects, &mut buf, &mut data, &mut w)?;
    field(&mut buf, &mut first, "boot");
    let boot: Map<String, Value> = out
        .boot
        .iter()
        .map(|(k, v)| (k.clone(), Value::Array(v.iter().cloned().map(Value::String).collect())))
        .collect();
    emit(&Value::Object(boot), &mut buf, &mut data)?;
    field(&mut buf, &mut first, "problems");
    emit(
        &Value::Array(out.problems.iter().cloned().map(Value::String).collect()),
        &mut buf,
        &mut data,
    )?;
    for key in out.order.iter() {
        match *key {
            "sources" => {
                if let Some(s) = &sources {
                    field(&mut buf, &mut first, "sources");
                    emit(s, &mut buf, &mut data)?;
                }
            }
            "exposed" => {
                if let Some(x) = &out.exposed {
                    field(&mut buf, &mut first, "exposed");
                    let m: Map<String, Value> = x.iter().map(|(k, v)| (k.clone(), Value::String(v.clone()))).collect();
                    emit(&Value::Object(m), &mut buf, &mut data)?;
                }
            }
            "exposedBoot" => {
                if let Some(x) = &out.exposed_boot {
                    field(&mut buf, &mut first, "exposedBoot");
                    emit(
                        &Value::Array(x.iter().cloned().map(Value::String).collect()),
                        &mut buf,
                        &mut data,
                    )?;
                }
            }
            _ => {}
        }
    }
    if let Some(link) = &config.link {
        field(&mut buf, &mut first, "link");
        let rel = relative_path(parent, link);
        json::string(&rel, &mut buf);
    }
    if let Some(d) = &files_dir {
        field(&mut buf, &mut first, "filesDir");
        json::string(d, &mut buf);
    }
    buf.push('}');
    flush(&mut buf, &mut w, true)?;
    w.flush().map_err(io)?;
    Ok(())
}

/// `path.relative(from, to)` with `/`.
fn relative_path(from: &Path, to: &Path) -> String {
    let f: Vec<_> = from.components().collect();
    let t: Vec<_> = to.components().collect();
    let mut i = 0;
    while i < f.len() && i < t.len() && f[i] == t[i] {
        i += 1;
    }
    let mut parts: Vec<String> = Vec::new();
    for _ in i..f.len() {
        parts.push("..".into());
    }
    for c in &t[i..] {
        parts.push(c.as_os_str().to_string_lossy().to_string());
    }
    parts.join("/")
}
