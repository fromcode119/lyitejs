//! The translation step: the one place a server build becomes the program the runtime runs.
//!
//! Today the translator is the TypeScript one in `compiler/`, run with Node. When the translator is a Rust
//! function, this file is the only one that changes: `Translator::translate` takes the build file the app step
//! wrote (see `compiler/src/build.ts`) and leaves the program beside it, whatever does the work.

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

    /// Translates the server build a build file names into its program.
    pub fn translate(&self, build_file: &Path, allow_problems: bool) -> Result<String, String> {
        let file = build_file.to_string_lossy();
        let mut args = vec!["build", &*file];
        if allow_problems {
            args.push("--allow-problems");
        }
        self.node(&args, build_file.parent().unwrap_or(Path::new(".")))
            .map(|text| text.lines().next().unwrap_or("").to_string())
    }
}
