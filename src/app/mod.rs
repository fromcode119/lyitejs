//! An ordinary React app, served by lyite.
//!
//! `lyite build <app>` builds the app with its own Vite config (once for the browser, once for the server), then
//! translates the server build into the program this process runs. `lyite serve <app>` answers each page with the
//! app's own `index.html` and the page rendered into it, and the files the build wrote. See `docs/react-apps.md`.

mod build;
pub mod prepare;
pub mod site;

pub use build::{build, changed_at, is_stale, Built};

use std::path::Path;

/// Whether `dir` is a React app lyite builds: a `package.json` and the `index.html` that loads its client entry.
pub fn is_app(dir: &Path) -> bool {
    dir.join("package.json").is_file() && dir.join("index.html").is_file()
}

/// Where the build writes, under the app.
pub const OUT: &str = ".lyite";

/// `lyite dev <app>`: serves the app, and builds and serves it again when a file it reads changes. The browser is
/// refreshed by hand. A build that fails is reported, and the next change tries again.
pub fn dev(app: &Path, serve_flags: &[String]) -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let start = || {
        std::process::Command::new(&exe)
            .arg("serve")
            .arg(app)
            .args(serve_flags)
            .spawn()
            .map_err(|e| format!("cannot start the server: {e}"))
    };
    let mut seen = changed_at(app);
    let mut child = start()?;
    loop {
        std::thread::sleep(std::time::Duration::from_millis(400));
        let now = changed_at(app);
        if now > seen {
            seen = now;
            eprintln!("lyite: a file changed, building again");
            let _ = child.kill();
            let _ = child.wait();
            child = start()?;
        }
    }
}
