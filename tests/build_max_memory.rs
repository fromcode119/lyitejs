//! `lyite build --max-memory <MB>`: a build that passes its limit stops alone, with a message and its own exit code;
//! one inside the limit is built as without the flag.

use std::path::Path;
use std::process::Command;

fn build_file(dir: &Path) -> std::path::PathBuf {
    std::fs::create_dir_all(dir.join("src")).unwrap();
    std::fs::write(
        dir.join("tsconfig.json"),
        r#"{"compilerOptions":{"target":"es2022","module":"esnext","moduleResolution":"bundler","noLib":true,"types":[]},"include":["src"]}"#,
    )
    .unwrap();
    std::fs::write(
        dir.join("src/entry.ts"),
        "export function page(n: number) { return { n: n + 1 }; }\n",
    )
    .unwrap();
    let build = dir.join("build.json");
    std::fs::write(
        &build,
        r#"{"tsconfig":"tsconfig.json","entries":[{"file":"src/entry.ts","export":"page"}],"out":"program.json"}"#,
    )
    .unwrap();
    build
}

fn lyite(args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_lyite")).args(args).output().unwrap()
}

#[test]
fn a_build_over_its_limit_stops_with_a_message_and_its_own_exit_code() {
    let dir = std::env::temp_dir().join(format!("lyite-max-memory-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let build = build_file(&dir);
    let file = build.to_str().unwrap();

    // The syntax tree of a file this size takes more than a megabyte.
    let mut text = std::fs::read_to_string(dir.join("src/entry.ts")).unwrap();
    for n in 0..4000 {
        text.push_str(&format!(
            "export function unused{n}(a: number, b: string) {{ return {{ a, b, n: {n} }}; }}\n"
        ));
    }
    std::fs::write(dir.join("src/entry.ts"), text).unwrap();
    let over = lyite(&["build", file, "--max-memory", "1"]);
    assert_eq!(over.status.code(), Some(3), "{}", String::from_utf8_lossy(&over.stderr));
    let message = String::from_utf8_lossy(&over.stderr);
    assert!(
        message.contains("out of memory") && message.contains("1 MiB") && message.contains("--max-memory"),
        "{message}"
    );
    // A build that stopped is not a program: the within-limit build below replaces whatever it began.
    let _ = std::fs::remove_file(dir.join("program.json"));

    let within = lyite(&["build", file, "--max-memory", "4096"]);
    assert!(within.status.success(), "{}", String::from_utf8_lossy(&within.stderr));
    assert!(dir.join("program.json").exists());

    let bad = lyite(&["build", file, "--max-memory", "lots"]);
    assert_eq!(bad.status.code(), Some(1));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_build_keeps_what_it_translated_beside_the_output_and_leaves_nothing_there() {
    let dir = std::env::temp_dir().join(format!("lyite-spill-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let build = build_file(&dir);
    let done = lyite(&["build", build.to_str().unwrap(), "--allow-problems"]);
    assert!(done.status.success(), "{}", String::from_utf8_lossy(&done.stderr));
    let program: serde_json::Value = serde_json::from_slice(&std::fs::read(dir.join("program.json")).unwrap()).unwrap();
    assert!(program["globals"]
        .as_object()
        .unwrap()
        .values()
        .any(|g| g.to_string().contains("page")));
    let mut names: Vec<String> = std::fs::read_dir(&dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().to_string())
        .collect();
    names.sort();
    assert!(!names.iter().any(|n| n.ends_with(".spill")), "{names:?}");
    let _ = std::fs::remove_dir_all(&dir);
}
