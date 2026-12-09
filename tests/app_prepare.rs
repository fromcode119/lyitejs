//! `lyite build`'s first step, in Rust, against the TypeScript one it replaced: the same app must get the same
//! `.lyite/` files, byte for byte. Needs Node and `compiler/node_modules`; without them the test passes nothing.

use std::path::Path;
use std::process::Command;

fn write(dir: &Path, name: &str, text: &str) {
    let p = dir.join(name);
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, text).unwrap();
}

const INDEX: &str =
    r#"<html><body><div id="root"></div><script type="module" src="/src/main.tsx"></script></body></html>"#;

const MAIN: &str = "import * as React from 'react';\nimport { createRoot } from 'react-dom/client';\nimport { BrowserRouter, Route as R } from 'react-router-dom';\nimport './index.css';\nimport App from './App';\nconst flag = 1;\ncreateRoot(document.getElementById('root')!).render(\n  <React.StrictMode>\n    <BrowserRouter basename=\"/x\">\n      <App flag={flag} />\n    </BrowserRouter>\n  </React.StrictMode>,\n);\n";

fn apps() -> Vec<(&'static str, Vec<(&'static str, String)>)> {
    let pkg = |v: &str| format!("{{\"version\":\"{v}\"}}");
    vec![
        (
            "router 6",
            vec![
                ("index.html", INDEX.into()),
                ("src/main.tsx", MAIN.into()),
                ("node_modules/react-router-dom/package.json", pkg("6.30.1")),
                ("node_modules/react-router/package.json", pkg("6.30.1")),
                ("node_modules/react/package.json", pkg("19.1.0")),
            ],
        ),
        (
            "router 7",
            vec![
                ("index.html", INDEX.into()),
                ("src/main.tsx", MAIN.replace("react-router-dom", "react-router")),
                ("node_modules/react-router/package.json", pkg("7.1.0")),
                ("node_modules/react/package.json", pkg("19.2.0")),
            ],
        ),
        (
            "no router",
            vec![
                ("index.html", INDEX.replace("root", "app")),
                ("src/main.tsx", "import { createRoot } from 'react-dom/client';\nimport App from './App';\nconst el = document.getElementById('app');\ncreateRoot(el!).render(<App />);\n".into()),
            ],
        ),
        (
            "lyite.json server",
            vec![
                ("index.html", INDEX.into()),
                ("src/main.tsx", "// client\n".into()),
                ("lyite.json", "{\"server\":\"ssr/render.tsx\",\"export\":\"page\",\"mount\":\"root\"}".into()),
                ("ssr/render.tsx", "export function page(url: string) { return url; }\n".into()),
            ],
        ),
        (
            "own server entry",
            vec![
                ("index.html", INDEX.into()),
                ("src/main.tsx", "// client\n".into()),
                ("src/entry-server.tsx", "export function render(url: string) { return url; }\n".into()),
            ],
        ),
    ]
}

fn snapshot(dir: &Path) -> Vec<(String, Vec<u8>)> {
    let lyite = dir.join(".lyite");
    let mut out = Vec::new();
    let mut stack = vec![lyite.clone()];
    while let Some(d) = stack.pop() {
        for e in std::fs::read_dir(&d).unwrap().flatten() {
            let p = e.path();
            if p.is_dir() {
                stack.push(p);
            } else {
                let rel = p.strip_prefix(&lyite).unwrap().to_string_lossy().to_string();
                // The tree the entry names is absolute: made relative to the app so two copies compare.
                let bytes =
                    String::from_utf8_lossy(&std::fs::read(&p).unwrap()).replace(&*dir.to_string_lossy(), "<app>");
                out.push((rel, bytes.into_bytes()));
            }
        }
    }
    out.sort();
    out
}

#[test]
fn rust_prepare_matches_the_typescript_one() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    if !root.join("compiler/node_modules").exists() || Command::new("node").arg("--version").output().is_err() {
        eprintln!("skipped: needs node and compiler/node_modules");
        return;
    }
    let tmp = std::env::temp_dir().join(format!("lyite-prepare-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    for (i, (name, files)) in apps().into_iter().enumerate() {
        let (a, b) = (tmp.join(format!("{i}-ts")), tmp.join(format!("{i}-rs")));
        for dir in [&a, &b] {
            for (f, text) in &files {
                write(dir, f, text);
            }
        }
        let out = Command::new("node")
            .arg(root.join("compiler/src/cli.ts"))
            .arg("app")
            .arg(&a)
            .output()
            .unwrap();
        assert!(out.status.success(), "{name}: {}", String::from_utf8_lossy(&out.stderr));
        lyite::app::prepare::prepare(&b).unwrap_or_else(|e| panic!("{name}: {e}"));
        let (sa, sb) = (snapshot(&a), snapshot(&b));
        let names: Vec<_> = sa.iter().map(|x| &x.0).collect();
        assert_eq!(names, sb.iter().map(|x| &x.0).collect::<Vec<_>>(), "{name}: files");
        for ((n, x), (_, y)) in sa.iter().zip(sb.iter()) {
            assert_eq!(String::from_utf8_lossy(x), String::from_utf8_lossy(y), "{name}: {n}");
        }
    }
    let _ = std::fs::remove_dir_all(&tmp);
}
