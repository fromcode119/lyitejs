#![cfg(unix)]
use lyite::server::{serve, ServeOptions};
use std::io::{Read, Write};
use std::os::unix::net::UnixStream;
use std::time::Duration;

fn call(socket: &str, request: &str) -> String {
    for _ in 0..50 {
        if let Ok(mut stream) = UnixStream::connect(socket) {
            stream.write_all(request.as_bytes()).unwrap();
            let mut response = String::new();
            stream.read_to_string(&mut response).unwrap();
            return response;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    panic!("server did not start");
}

fn post(socket: &str, body: &str) -> String {
    call(
        socket,
        &format!(
            "POST /render HTTP/1.1\r\nHost: x\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{body}",
            body.len()
        ),
    )
}

#[test]
fn renders_over_http_and_rejects_bad_requests() {
    let dir = std::env::temp_dir().join(format!("lyite-server-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("hello.html"), "<h1>\n  Hi {{ name }}\n</h1>").unwrap();
    std::fs::write(dir.join("inc.html"), r#"{% include "b-" ~ k ~ ".html" %}"#).unwrap();
    std::fs::write(dir.join("b-a.html"), "<p>{{ v }}</p>").unwrap();
    std::fs::write(dir.join("deep.html"), r#"<div>{% include "inc.html" %}</div>"#).unwrap();
    std::fs::write(dir.join("no.html"), "<p>{{ fallback(\"odd\") }}</p>").unwrap();
    let socket = dir.join("s.sock").to_string_lossy().to_string();
    let options = ServeOptions {
        templates: dir.clone(),
        mounts: Vec::new(),
        listen: format!("unix:{socket}"),
        max_connections: 8,
        request_timeout: Duration::from_millis(800),
        watch: true,
        max_body: 120,
        socket_mode: None,
        ..ServeOptions::default()
    };
    std::thread::spawn(move || serve(options).unwrap());

    let health = call(&socket, "GET /health HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n");
    assert!(health.starts_with("HTTP/1.1 200"), "{health}");
    let expected = format!(r#"{{"status":"ok","templates":5,"pid":{}}}"#, std::process::id());
    assert!(health.ends_with(&expected), "{health}");

    // A missing include is "not converted yet" (404); text that merely says so is just text (200).
    let missing = post(&socket, r#"{"template":"inc.html","data":{"k":"z"}}"#);
    assert!(missing.starts_with("HTTP/1.1 404"), "{missing}");
    let words = post(
        &socket,
        r#"{"template":"inc.html","data":{"k":"a","v":"template not found"}}"#,
    );
    assert!(
        words.starts_with("HTTP/1.1 200") && words.ends_with("<p>template not found</p>"),
        "{words}"
    );
    // Two includes deep, a missing template is still "not converted yet", and the answer names it.
    let nested = post(&socket, r#"{"template":"deep.html","data":{"k":"z"}}"#);
    assert!(
        nested.starts_with("HTTP/1.1 404") && nested.contains("b-z.html"),
        "{nested}"
    );
    let declined = post(&socket, r#"{"template":"no.html","data":{}}"#);
    assert!(
        declined.starts_with("HTTP/1.1 404") && declined.contains("not handled by templates: odd"),
        "{declined}"
    );
    let ok = post(&socket, r#"{"template":"hello.html","data":{"name":"<Ann>"}}"#);
    assert!(ok.starts_with("HTTP/1.1 200"), "{ok}");
    assert!(ok.contains("Server-Timing: render;dur="), "{ok}");
    assert!(ok.ends_with("<h1>Hi &lt;Ann&gt;</h1>"), "{ok}");

    std::thread::sleep(Duration::from_millis(1100));
    std::fs::write(dir.join("hello.html"), "<h2>{{ name }}</h2>").unwrap();
    let reloaded = post(&socket, r#"{"template":"hello.html","data":{"name":"B"}}"#);
    assert!(reloaded.ends_with("<h2>B</h2>"), "{reloaded}");

    assert!(post(&socket, "not json").starts_with("HTTP/1.1 400"));
    assert!(post(&socket, r#"{"data":{}}"#).starts_with("HTTP/1.1 400"));
    assert!(post(&socket, r#"{"template":"missing.html"}"#).starts_with("HTTP/1.1 404"));
    let big = format!(r#"{{"template":"hello.html","data":{{"name":"{}"}}}}"#, "x".repeat(100));
    assert!(post(&socket, &big).starts_with("HTTP/1.1 413"));
    assert!(call(&socket, "GET /render HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n").starts_with("HTTP/1.1 405"));
    assert!(call(&socket, "GET /x HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n").starts_with("HTTP/1.1 404"));

    // A client that never finishes its request is cut off, and others are served meanwhile.
    let mut slow = UnixStream::connect(&socket).unwrap();
    slow.write_all(b"POST /render HTTP/1.1\r\nContent-Length: 40\r\n\r\n{\"temp")
        .unwrap();
    let started = std::time::Instant::now();
    let meanwhile = call(&socket, "GET /health HTTP/1.1\r\nHost: x\r\n\r\n");
    assert!(meanwhile.starts_with("HTTP/1.1 200"), "{meanwhile}");
    assert!(started.elapsed() < Duration::from_millis(300));
    let mut answer = String::new();
    slow.read_to_string(&mut answer).unwrap();
    assert!(answer.starts_with("HTTP/1.1 408"), "{answer}");
    assert!(started.elapsed() < Duration::from_secs(2));

    let report = post(
        &socket,
        r#"{"template":"hello.html","data":{"name":"R","t":{"a":{"b":"x"}}},"report":true,"track":["t"]}"#,
    );
    assert!(report.contains("Content-Type: application/json"), "{report}");
    assert!(
        report.ends_with(r#"{"html":"<h2>R</h2>","templates":["hello.html"],"reads":{"t":[]}}"#),
        "{report}"
    );
    assert!(post(&socket, r#"{"template":"nope.html"}"#).starts_with("HTTP/1.1 404"));

    let chunked = call(
        &socket,
        "POST /render HTTP/1.1\r\nTransfer-Encoding: chunked\r\n\r\n0\r\n\r\n",
    );
    assert!(chunked.starts_with("HTTP/1.1 411"), "{chunked}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn sets_the_socket_mode_it_is_given() {
    use std::os::unix::fs::PermissionsExt;
    let dir = std::env::temp_dir().join(format!("lyite-mode-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("a.html"), "<p></p>").unwrap();
    let socket = dir.join("m.sock").to_string_lossy().to_string();
    let options = ServeOptions {
        templates: dir.clone(),
        listen: format!("unix:{socket}"),
        socket_mode: Some(0o666),
        ..ServeOptions::default()
    };
    std::thread::spawn(move || serve(options).unwrap());

    let health = call(&socket, "GET /health HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n");
    assert!(health.starts_with("HTTP/1.1 200"), "{health}");
    let mode = std::fs::metadata(&socket).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o666);
    let _ = std::fs::remove_dir_all(&dir);
}

fn put(socket: &str, name: &str, body: &str) -> String {
    call(
        socket,
        &format!(
            "PUT /shared/{name} HTTP/1.1\r\nHost: x\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{body}",
            body.len()
        ),
    )
}

#[test]
fn renders_with_a_value_stored_once() {
    let dir = std::env::temp_dir().join(format!("lyite-shared-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("p.html"), "<p>{{ t.nav.home }} {{ name }}</p>").unwrap();
    let socket = dir.join("sh.sock").to_string_lossy().to_string();
    let options = ServeOptions {
        templates: dir.clone(),
        listen: format!("unix:{socket}"),
        ..ServeOptions::default()
    };
    std::thread::spawn(move || serve(options).unwrap());

    let render = r#"{"template":"p.html","data":{"name":"Ana","t":{"nav":{"home":"ignored"}}},"report":true,"track":["t"],"shared":{"t":"bg-1"}}"#;
    let missing = post(&socket, render);
    assert!(missing.starts_with("HTTP/1.1 409"), "{missing}");
    assert!(missing.ends_with("shared value not stored: bg-1"), "{missing}");

    let stored = put(&socket, "bg-1", r#"{"nav":{"home":"Начало","about":"За нас"}}"#);
    assert!(stored.starts_with("HTTP/1.1 204"), "{stored}");
    let page = post(&socket, render);
    assert!(page.starts_with("HTTP/1.1 200"), "{page}");
    assert!(page.contains(r#""html":"<p>Начало Ana</p>""#), "{page}");
    assert!(page.contains(r#""reads":{"t":["nav.home"]}"#), "{page}");

    let bad = put(&socket, "a/b", "{}");
    assert!(
        bad.starts_with("HTTP/1.1 400") || bad.starts_with("HTTP/1.1 404"),
        "{bad}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn keeps_stored_values_within_the_budget_and_forgets_the_one_used_longest_ago() {
    let dir = std::env::temp_dir().join(format!("lyite-budget-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("p.html"), "<p>{{ t.word }}</p>").unwrap();
    let socket = dir.join("b.sock").to_string_lossy().to_string();
    let options = ServeOptions {
        templates: dir.clone(),
        listen: format!("unix:{socket}"),
        max_shared_bytes: 110,
        ..ServeOptions::default()
    };
    std::thread::spawn(move || serve(options).unwrap());
    let render = |name: &str| {
        post(
            &socket,
            &format!(r#"{{"template":"p.html","data":{{}},"report":true,"shared":{{"t":"{name}"}}}}"#),
        )
    };
    let word = |w: &str| format!(r#"{{"word":"{w}","pad":"{}"}}"#, "x".repeat(30));
    assert!(put(&socket, "a", &word("one")).starts_with("HTTP/1.1 204"));
    assert!(put(&socket, "b", &word("two")).starts_with("HTTP/1.1 204"));
    // Using `a` makes `b` the one used longest ago.
    let first = render("a");
    assert!(first.contains("<p>one</p>"), "{first}");
    assert!(put(&socket, "c", &word("three")).starts_with("HTTP/1.1 204"));
    assert!(render("a").contains("<p>one</p>"), "a is kept");
    assert!(render("c").contains("<p>three</p>"), "c is kept");
    let forgotten = render("b");
    assert!(forgotten.starts_with("HTTP/1.1 409"), "{forgotten}");
    let _ = std::fs::remove_dir_all(&dir);
}

fn post_to(socket: &str, path: &str, body: &str) -> String {
    call(
        socket,
        &format!(
            "POST {path} HTTP/1.1\r\nHost: x\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{body}",
            body.len()
        ),
    )
}

#[test]
fn runs_a_translated_program() {
    let dir = std::env::temp_dir().join(format!("lyite-program-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    // `echo(x)` answers its argument; `broken(x)` calls what is not a function.
    let program = serde_json::json!({
        "version": 1,
        "entries": { "echo": "m#echo@0", "broken": "m#broken@0" },
        "globals": {
            "m#echo@0": { "fn": { "params": [{ "pat": { "k": "id", "n": "x" } }], "body": [{ "k": "ret", "v": { "k": "var", "n": "x" } }] } },
            "m#broken@0": { "fn": { "params": [{ "pat": { "k": "id", "n": "x" } }], "body": [{ "k": "ret", "v":
                { "k": "call", "f": { "k": "get", "o": { "k": "var", "n": "x" }, "p": { "k": "lit", "v": "nope" } }, "a": [] } }] } }
        }
    });
    std::fs::write(dir.join("program.json"), program.to_string()).unwrap();
    let socket = dir.join("s.sock").to_string_lossy().to_string();
    let options = ServeOptions {
        templates: dir.join("none"),
        listen: format!("unix:{socket}"),
        program: Some(dir.join("program.json")),
        ..ServeOptions::default()
    };
    std::thread::spawn(move || serve(options).unwrap());

    let health = call(&socket, "GET /health HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n");
    assert!(health.contains(r#""entries":["broken","echo"]"#), "{health}");
    let answer = post_to(&socket, "/logic/echo", r#"{"args":["<b>as it is</b>"],"now":0}"#);
    assert!(answer.starts_with("HTTP/1.1 200"), "{answer}");
    assert!(answer.ends_with("\r\n\r\n<b>as it is</b>"), "{answer}");
    let json = post_to(&socket, "/logic/echo", r#"{"args":[{"a":[1,"x"]}]}"#);
    assert!(json.ends_with(r#"{"a":[1,"x"]}"#), "{json}");
    let thrown = post_to(&socket, "/logic/broken", r#"{"args":[{}]}"#);
    assert!(
        thrown.starts_with("HTTP/1.1 500") && thrown.ends_with("render failed"),
        "{thrown}"
    );
    assert!(post_to(&socket, "/logic/other", "{}").starts_with("HTTP/1.1 404"));
    assert!(post_to(&socket, "/logic/echo", r#"{"args":1}"#).starts_with("HTTP/1.1 400"));
    assert!(call(
        &socket,
        "GET /logic/echo HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n"
    )
    .starts_with("HTTP/1.1 405"));
    std::fs::remove_dir_all(&dir).unwrap();
}
