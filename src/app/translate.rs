//! The translation step: the one place a server build becomes the program the runtime runs.
//!
//! The translation of the server build is the Rust translator in this binary (`crate::translator`). What still runs
//! in Node is the step before it, `Translator::prepare`: it reads the app's `index.html` and client entry and writes
//! the build file and the Vite configs, with the TypeScript compiler API; Vite itself, which bundles the app, is
//! Node too.

use std::path::{Path, PathBuf};
use std::process::Command;

/// What translates a build file into a program.
pub struct Translator {
    compiler: PathBuf,
}

impl Translator {
    /// Finds the translator: `LYITE_COMPILER`, or the `compiler/` of the checkout this binary was built in, or
    /// `../share/lyite/compiler` beside an installed binary.
    pub fn find() -> Result<Translator, String> {
        let mut places: Vec<PathBuf> = Vec::new();
        if let Some(path) = std::env::var_os("LYITE_COMPILER") {
            places.push(path.into());
        }
        if let Ok(exe) = std::env::current_exe() {
            for up in [2usize, 3] {
                if let Some(root) = exe.ancestors().nth(up + 1) {
                    places.push(root.join("compiler"));
                }
            }
            if let Some(prefix) = exe.ancestors().nth(2) {
                places.push(prefix.join("share/lyite/compiler"));
            }
        }
        let compiler = places
            .iter()
            .find(|p| p.join("src/cli.ts").is_file())
            .ok_or("cannot find lyite's translator (the compiler/ directory of the lyite repository): set LYITE_COMPILER to it")?
            .clone();
        if !compiler.join("node_modules/typescript").is_dir() {
            return Err(format!(
                "the translator has not installed its packages: run `npm install` in {}",
                compiler.display()
            ));
        }
        Ok(Translator { compiler })
    }

    fn node(&self, args: &[&str], cwd: &Path) -> Result<String, String> {
        let output = Command::new("node")
            .arg(self.compiler.join("src/cli.ts"))
            .args(args)
            .current_dir(cwd)
            .output()
            .map_err(|e| format!("cannot run node (Node 22.18 or newer, which lyite's translator needs today): {e}"))?;
        let text = String::from_utf8_lossy(&output.stdout).into_owned();
        if output.status.success() {
            return Ok(text);
        }
        let errors = String::from_utf8_lossy(&output.stderr);
        // The translator names what it could not translate on its standard output, and a failure of its own on
        // its standard error; the person running the build needs whichever there is.
        let detail = [text.trim(), errors.trim()]
            .iter()
            .filter(|s| !s.is_empty())
            .map(|s| s.to_string())
            .collect::<Vec<_>>()
            .join("\n");
        Err(detail)
    }

    /// Reads the app's index.html and client entry and writes what the build needs under `<app>/.lyite`. Answers
    /// what it found, as JSON.
    pub fn prepare(&self, app: &Path) -> Result<serde_json::Value, String> {
        let text = self.node(&["app", &app.to_string_lossy()], app)?;
        serde_json::from_str(text.trim()).map_err(|e| format!("the translator's answer is not JSON: {e}"))
    }

    /// Translates the server build a build file names into its program. This is the Rust translator, in this
    /// binary: no Node runs for it.
    pub fn translate(&self, build_file: &Path, allow_problems: bool) -> Result<String, String> {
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
}
