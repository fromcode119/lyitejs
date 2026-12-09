#![cfg(unix)]
use lyite::app::site::Site;
use lyite::server::{serve, ServeOptions};
use std::io::{Read, Write};
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::time::Duration;

fn get(socket: &str, request_line: &str) -> String {
    for _ in 0..50 {
        if let Ok(mut stream) = UnixStream::connect(socket) {
            stream
                .write_all(format!("{request_line} HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n").as_bytes())
                .unwrap();
            let mut response = Vec::new();
            stream.read_to_end(&mut response).unwrap();
            return String::from_utf8_lossy(&response).into_owned();
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    panic!("server did not start");
}

/// What `lyite build` leaves under `.lyite`, written by hand: the program returns the URL it is called with, or
/// calls what is not a function when the URL says so.
fn app(dir: &Path, index: &str) {
    let out = dir.join(".lyite");
    std::fs::create_dir_all(out.join("client/assets")).unwrap();
    std::fs::write(
        out.join("app.json"),
        r#"{"mount":"root","entry":"render","source":"app","hydrate":true}"#,
    )
    .unwrap();
    std::fs::write(out.join("client/index.html"), index).unwrap();
    std::fs::write(out.join("client/assets/app-1a2b.css"), "body{margin:0}").unwrap();
    std::fs::write(out.join("client/robots.txt"), "User-agent: *").unwrap();
    std::fs::write(dir.join("secret.txt"), "private").unwrap();
    let program = serde_json::json!({
        "version": 1,
        "entries": { "render": "m#render@0" },
        "globals": {
            "m#render@0": { "fn": { "params": [{ "pat": { "k": "id", "n": "url" } }], "body": [
                { "k": "if", "c": { "k": "bin", "op": "===", "a": { "k": "var", "n": "url" }, "b": { "k": "lit", "v": "/boom" } },
                  "t": [{ "k": "ret", "v": { "k": "call", "f": { "k": "get", "o": { "k": "var", "n": "url" }, "p": { "k": "lit", "v": "nope" } }, "a": [] } }], "e": [] },
                { "k": "ret", "v": { "k": "var", "n": "url" } }] } }
        }
    });
    std::fs::write(out.join("program.json"), program.to_string()).unwrap();
}

#[test]
fn serves_pages_in_the_apps_document_and_its_built_files() {
    let dir = std::env::temp_dir().join(format!("lyite-app-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    app(
        &dir,
        "<html><body><div id=\"root\"><p>Loading</p></div><script src=\"/assets/a.js\"></script></body></html>",
    );
    let socket = dir.join("s.sock").to_string_lossy().to_string();
    let options = ServeOptions {
        templates: dir.join("none"),
        listen: format!("unix:{socket}"),
        program: Some(dir.join(".lyite/program.json")),
        app: Some(Site::load(&dir).unwrap()),
        ..ServeOptions::default()
    };
    std::thread::spawn(move || serve(options).unwrap());

    // A page: the app's document, the placeholder replaced by the render, the mount marked for hydration.
    let page = get(&socket, "GET /about?tab=2");
    assert!(page.starts_with("HTTP/1.1 200"), "{page}");
    assert!(page.contains("Server-Timing: render;dur="), "{page}");
    assert!(
        page.ends_with(
            "<html><body><div id=\"root\" data-lyite>/about?tab=2</div><script src=\"/assets/a.js\"></script></body></html>"
        ),
        "{page}"
    );
    // HEAD: the same headers, no body.
    let head = get(&socket, "HEAD /about");
    assert!(head.starts_with("HTTP/1.1 200") && head.ends_with("\r\n\r\n"), "{head}");
    assert!(head.contains("Content-Length: 1"), "{head}");
    // A hashed file is kept by the browser for good; a plain one is asked about each time.
    let css = get(&socket, "GET /assets/app-1a2b.css");
    assert!(
        css.contains("Content-Type: text/css") && css.contains("immutable") && css.ends_with("body{margin:0}"),
        "{css}"
    );
    let robots = get(&socket, "GET /robots.txt");
    assert!(
        robots.contains("Cache-Control: no-cache") && robots.ends_with("User-agent: *"),
        "{robots}"
    );
    // A name with an extension that is not a file is not a page; nothing outside the build is reachable.
    assert!(get(&socket, "GET /missing.png").starts_with("HTTP/1.1 404"));
    assert!(get(&socket, "GET /../secret.txt").starts_with("HTTP/1.1 404"));
    assert!(get(&socket, "GET /assets/../../secret.txt").starts_with("HTTP/1.1 404"));
    assert!(get(&socket, "POST /about").starts_with("HTTP/1.1 405"));
    // A page that does not render is the app's own document, empty, and the browser renders it as it would without lyite.
    let broken = get(&socket, "GET /boom");
    assert!(
        broken.starts_with("HTTP/1.1 200") && broken.contains("X-Lyite: render-failed"),
        "{broken}"
    );
    assert!(
        broken.contains("<p>Loading</p>") && !broken.contains("data-lyite"),
        "{broken}"
    );
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn a_document_without_the_mount_element_is_refused_at_load() {
    let dir = std::env::temp_dir().join(format!("lyite-app-nomount-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    app(&dir, "<html><body><div id=\"other\"></div></body></html>");
    let error = Site::load(&dir).err().unwrap();
    assert!(error.contains("id=\"root\""), "{error}");
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn the_mount_element_is_found_past_nested_elements_of_its_name() {
    let dir = std::env::temp_dir().join(format!("lyite-app-nested-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    app(
        &dir,
        "<body><div id='root'><div><div>a</div></div></div><div>after</div></body>",
    );
    let site = Site::load(&dir).unwrap();
    assert_eq!(
        site.document(Some("X")),
        "<body><div id='root' data-lyite>X</div><div>after</div></body>"
    );
    std::fs::remove_dir_all(&dir).unwrap();
}
