//! The build file: what is accepted, how its paths are read, and what it refuses.

use lyite::translator::config::{parse_build_file, resolve};
use serde_json::json;
use std::path::{Path, PathBuf};

fn read(v: serde_json::Value) -> Result<lyite::translator::config::BuildConfig, String> {
    parse_build_file(&v, Path::new("/work/app"), Path::new("lyite.build.json")).map_err(|e| e.to_string())
}

#[test]
fn paths_are_made_absolute_from_the_file() {
    let c = read(json!({
        "tsconfig": "tsconfig.json",
        "projects": [{ "dir": "packages/ui", "tsconfig": "packages/ui/tsconfig.json" }],
        "entries": [{ "file": "src/page.tsx", "export": "Page", "as": "Home" }],
        "out": "../dist/program.json",
        "root": ".",
        "expose": [{ "specifier": "@acme/ui", "from": "src/page.tsx" }],
        "link": "prelude/program.json"
    }))
    .unwrap();
    assert_eq!(c.tsconfig, PathBuf::from("/work/app/tsconfig.json"));
    assert_eq!(c.projects[0].dir, PathBuf::from("/work/app/packages/ui"));
    assert_eq!(c.entries[0].file, PathBuf::from("/work/app/src/page.tsx"));
    assert_eq!(c.entries[0].as_name.as_deref(), Some("Home"));
    assert_eq!(c.out, PathBuf::from("/work/dist/program.json"));
    assert_eq!(c.root, Some(PathBuf::from("/work/app")));
    assert_eq!(c.expose[0].specifier, "@acme/ui");
    assert_eq!(c.link, Some(PathBuf::from("/work/app/prelude/program.json")));
    assert_eq!(resolve(Path::new("/a/b"), "/x/../y"), PathBuf::from("/y"));
}

#[test]
fn what_is_missing_or_wrong_is_named() {
    let ok = || json!({ "tsconfig": "t.json", "entries": [{ "file": "a.ts", "export": "A" }], "out": "o.json" });
    assert!(read(ok()).is_ok());
    let with = |key: &str, value: serde_json::Value| {
        let mut v = ok();
        v[key] = value;
        read(v).unwrap_err()
    };
    assert!(with("tsconfig", json!("")).ends_with("\"tsconfig\" must be a path"));
    assert!(with("out", json!(3)).ends_with("\"out\" must be a path"));
    assert!(with("entries", json!([])).ends_with("\"entries\" must list at least one entry"));
    assert!(with("entries", json!([{ "file": "a.ts" }])).ends_with("entries[0].export must name an export"));
    assert!(
        with("entries", json!([{ "file": "a.ts", "export": "A", "as": "" }])).ends_with("entries[0].as must be a name")
    );
    assert!(with("projects", json!({})).ends_with("\"projects\" must be a list"));
    assert!(with("projects", json!([{ "dir": "x" }])).ends_with("\"projects[0].tsconfig\" must be a path"));
    assert!(with("expose", json!({})).ends_with("\"expose\" must be a list"));
    assert!(with("expose", json!([{ "from": "a.ts" }])).ends_with("expose[0].specifier must name a module"));
    // A prelude offers modules and has no entry of its own.
    let mut prelude = ok();
    prelude["entries"] = json!([]);
    prelude["expose"] = json!([{ "specifier": "@acme/ui", "from": "a.ts" }]);
    assert!(read(prelude).is_ok());
}
