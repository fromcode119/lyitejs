//! The Rust translator against the TypeScript one: the same app built by both must give the same `program.json`,
//! byte for byte. Needs Node and `compiler/node_modules`; without them the test says so and passes nothing.

use std::path::{Path, PathBuf};
use std::process::Command;

fn write(dir: &Path, name: &str, text: &str) {
    let p = dir.join(name);
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, text).unwrap();
}

fn app(dir: &Path, out: &str) -> PathBuf {
    write(
        dir,
        "tsconfig.json",
        r#"{"compilerOptions":{"target":"es2022","module":"esnext","moduleResolution":"bundler","noLib":true,"types":[],"strict":true},"include":["src"]}"#,
    );
    write(dir, "src/util.ts", "export const double = (n: number): number => n * 2;\nexport class Counter {\n  private n = 0;\n  next(): number { return ++this.n; }\n  static of(start: number) { const c = new Counter(); c.n = start; return c; }\n}\nexport enum Level { Low, High = 5 }\n");
    write(dir, "src/entry.ts", "import { double, Counter, Level } from './util';\nexport function page(data: { items: number[] }) {\n  const c = Counter.of(1);\n  const out: string[] = [];\n  for (const [i, x] of data.items.entries()) { out.push(`${i}:${double(x) + c.next()}`); }\n  try { if (Level.High > 1) throw new Error('x'); } catch (e) { out.push(String(e)); }\n  return { rows: out.map((r) => r.toUpperCase()), ...{ level: Level.Low }, t: typeof missing };\n}\n");
    let build = dir.join("build.json");
    std::fs::write(
        &build,
        format!(
            r#"{{"tsconfig":"tsconfig.json","entries":[{{"file":"src/entry.ts","export":"page"}}],"out":"{out}"}}"#
        ),
    )
    .unwrap();
    build
}

#[test]
fn rust_translator_matches_the_typescript_one() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let cli = root.join("compiler/src/cli.ts");
    if !root.join("compiler/node_modules").exists() || Command::new("node").arg("--version").output().is_err() {
        eprintln!("skipped: needs node and compiler/node_modules");
        return;
    }
    let tmp = std::env::temp_dir().join(format!("lyite-conformance-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    let (a, b) = (tmp.join("ts"), tmp.join("rs"));
    let ts_build = app(&a, "program.json");
    let rs_build = app(&b, "program.json");
    let node = Command::new("node")
        .arg(&cli)
        .arg("build")
        .arg(&ts_build)
        .output()
        .unwrap();
    assert!(node.status.success(), "{}", String::from_utf8_lossy(&node.stderr));
    let built = lyite::translator::build::build_file(&rs_build).unwrap();
    assert!(built.problems.is_empty(), "{:?}", built.problems);
    let expected = std::fs::read(a.join("program.json")).unwrap();
    let actual = std::fs::read(b.join("program.json")).unwrap();
    assert_eq!(String::from_utf8_lossy(&actual), String::from_utf8_lossy(&expected));
    let _ = std::fs::remove_dir_all(&tmp);
}
