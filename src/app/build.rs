//! `lyite build <app>`: the app's own Vite build for the browser, its own Vite build for the server, and the
//! translation of the server build into the program.

use super::OUT;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::SystemTime;

pub struct Built {
    /// `<app>/.lyite`
    pub out: PathBuf,
    pub program: PathBuf,
}

fn vite(app: &Path, config: &str, what: &str) -> Result<(), String> {
    let bin = app.join("node_modules/.bin/vite");
    if !bin.exists() {
        return Err(format!(
            "{}: vite is not installed: run `npm install` in the app (lyite builds with the app's own Vite)",
            app.display()
        ));
    }
    let output = Command::new(&bin)
        .args(["build", "--config", config])
        .current_dir(app)
        .output()
        .map_err(|e| format!("cannot run vite: {e}"))?;
    if output.status.success() {
        return Ok(());
    }
    Err(format!(
        "the app's {what} build failed:\n{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    ))
}

/// Translates the server build a build file names into its program, with the translator in this binary.
fn translate(build_file: &Path, allow_problems: bool) -> Result<String, String> {
    let built = crate::translator::build::build_file(build_file).map_err(|e| e.to_string())?;
    let summary = format!(
        "{}: {} declarations, {} modules, entries {}; {:.0} ms",
        built.out.display(),
        built.declarations,
        built.modules,
        built.entries.join(", "),
        built.ms
    );
    if built.problems.is_empty() || allow_problems {
        return Ok(summary);
    }
    let mut text = format!("{} part(s) could not be translated:", built.problems.len());
    for p in &built.problems {
        text.push_str("\n  ");
        text.push_str(p);
    }
    Err(text)
}

/// Builds the app. Code the translator cannot translate fails the build unless `allow_problems`: the program is then
/// written anyway, and a render that reaches such code fails.
pub fn build(app: &Path, allow_problems: bool) -> Result<Built, String> {
    let app = app.canonicalize().map_err(|e| format!("{}: {e}", app.display()))?;
    let found = super::prepare::prepare(&app)?;
    let out = app.join(OUT);
    let say = |what: &str| eprintln!("lyite: {what}");
    say(&format!(
        "server entry: {}",
        match found.app.source {
            "app" => "the app's own",
            _ => "written from the client entry",
        }
    ));
    vite(&app, &format!("{OUT}/vite.client.ts"), "browser")?;
    say("browser build done");
    vite(&app, &format!("{OUT}/vite.ssr.ts"), "server")?;
    say("server build done");
    let summary = translate(&out.join("build.json"), allow_problems)?;
    say(summary
        .trim_start_matches(&*out.to_string_lossy())
        .trim_start_matches('/'));
    Ok(Built {
        program: out.join("program.json"),
        out,
    })
}

/// The newest change under `dir` to a file the build reads, leaving out what the build writes and what is installed.
fn newest(dir: &Path, depth: usize) -> SystemTime {
    let mut latest = SystemTime::UNIX_EPOCH;
    let Ok(entries) = std::fs::read_dir(dir) else {
        return latest;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        let output_dir = depth == 0 && matches!(name.as_ref(), "dist" | "build" | "coverage");
        if output_dir || matches!(name.as_ref(), "node_modules" | ".git" | OUT) {
            continue;
        }
        let Ok(meta) = entry.metadata() else { continue };
        let at = if meta.is_dir() && depth < 12 {
            newest(&entry.path(), depth + 1)
        } else {
            meta.modified().unwrap_or(SystemTime::UNIX_EPOCH)
        };
        latest = latest.max(at);
    }
    latest
}

/// Whether the app changed since it was built, or was never built.
pub fn is_stale(app: &Path) -> bool {
    let Ok(built) = std::fs::metadata(app.join(OUT).join("program.json")).and_then(|m| m.modified()) else {
        return true;
    };
    newest(app, 0) > built
}

/// The newest change to a file the build reads.
pub fn changed_at(app: &Path) -> SystemTime {
    newest(app, 0)
}
