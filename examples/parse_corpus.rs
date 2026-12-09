//! Parses every code file under the given directories and reports what the parser refused and how long it took.
//!
//! cargo run --release --example parse_corpus -- <dir>...

use lyite::translator::source::{is_declaration_file, parse, Language};
use oxc_allocator::Allocator;
use std::path::{Path, PathBuf};
use std::time::Instant;

fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    let mut entries: Vec<_> = entries.flatten().collect();
    entries.sort_by_key(|e| e.file_name());
    for e in entries {
        let path = e.path();
        let Ok(kind) = e.file_type() else { continue };
        if kind.is_dir() {
            walk(&path, out);
        } else if kind.is_file() && Language::of(&path).is_code() && !is_declaration_file(&path) {
            out.push(path);
        }
    }
}

fn main() {
    let mut files = Vec::new();
    for dir in std::env::args().skip(1) {
        walk(Path::new(&dir), &mut files);
    }
    let started = Instant::now();
    let (mut bytes, mut refused) = (0usize, 0usize);
    for file in &files {
        let Ok(text) = std::fs::read_to_string(file) else {
            continue;
        };
        bytes += text.len();
        let allocator = Allocator::default();
        let parsed = parse(&allocator, file, &text);
        if !parsed.errors.is_empty() {
            refused += 1;
            let e = &parsed.errors[0];
            println!("{}:{} {}", file.display(), parsed.lines.line(e.at), e.message);
        }
    }
    println!(
        "{} files, {} bytes, {} refused, {} ms",
        files.len(),
        bytes,
        refused,
        started.elapsed().as_millis()
    );
}
