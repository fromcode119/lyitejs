//! `lyite parent`: servers made from one process that loaded the program they share.
#![cfg(target_os = "linux")]

use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::net::UnixStream;
use std::process::{Command, Stdio};
use std::time::Duration;

extern "C" {
    fn geteuid() -> u32;
}

fn post(socket: &str, path: &str, body: &str) -> String {
    for _ in 0..100 {
        if let Ok(mut stream) = UnixStream::connect(socket) {
            let request = format!(
                "POST {path} HTTP/1.1\r\nHost: x\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{body}",
                body.len()
            );
            stream.write_all(request.as_bytes()).unwrap();
            let mut response = String::new();
            stream.read_to_string(&mut response).unwrap();
            return response;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    panic!("server did not start");
}

#[test]
fn servers_are_made_from_the_parent_and_reported_when_they_end() {
    let dir = std::env::temp_dir().join(format!("lyite-parent-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let call = |name: &str| json!({ "k": "call", "f": { "k": "ref", "id": name }, "a": [] });
    let returns = |v: Value| json!({ "fn": { "params": [], "body": [{ "k": "ret", "v": v }] } });
    let write = |name: &str, program: Value| std::fs::write(dir.join(name), program.to_string()).unwrap();
    write(
        "prelude.json",
        json!({ "version": 1, "entries": { "word": "p#word@0" }, "globals": { "p#word@0": returns(json!({ "k": "lit", "v": "shared" })) } }),
    );
    write(
        "app.json",
        json!({ "version": 1, "link": "prelude.json", "entries": { "hello": "a#hello@0" }, "globals": { "a#hello@0": returns(call("p#word@0")) } }),
    );
    std::fs::write(dir.join("warm"), "POST /logic/word\n{\"args\":[]}").unwrap();
    let mut parent = Command::new(env!("CARGO_BIN_EXE_lyite"))
        .args(["parent", "--program"])
        .arg(dir.join("prelude.json"))
        .arg("--warm")
        .arg(dir.join("warm"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut orders = parent.stdin.take().unwrap();
    let mut answers = BufReader::new(parent.stdout.take().unwrap()).lines();
    let mut answer = |order: Option<Value>| -> Value {
        if let Some(order) = order {
            writeln!(orders, "{order}").unwrap();
        }
        serde_json::from_str(&answers.next().unwrap().unwrap()).unwrap()
    };
    assert_eq!(answer(None)["ready"], json!(true));

    // A parent run as root makes each server another user's: here `nobody`, which must reach the directory.
    let root = unsafe { geteuid() } == 0;
    if root {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o777)).unwrap();
    }
    let start = |id: &str, args: Value| {
        let mut order = json!({ "op": "start", "id": id, "args": args, "env": { "A": "b" } });
        if root {
            order["uid"] = json!(65534);
            order["gid"] = json!(65534);
        }
        order
    };
    let socket = dir.join("app.sock").to_string_lossy().to_string();
    let args = |program: &str| {
        json!([
            "serve",
            dir.join("none"),
            "--program",
            dir.join(program),
            "--listen",
            format!("unix:{socket}")
        ])
    };
    if root {
        let as_root = answer(Some(json!({ "op": "start", "id": "app", "args": args("app.json") })));
        assert_eq!(as_root["ok"], json!(false), "{as_root}");
    }
    let started = answer(Some(start("app", args("app.json"))));
    assert_eq!(started["ok"], json!(true), "{started}");
    let response = post(&socket, "/logic/hello", r#"{"args":[]}"#);
    assert!(response.ends_with("\r\n\r\nshared"), "{response}");

    let twice = answer(Some(start("app", args("app.json"))));
    assert_eq!(twice["ok"], json!(false), "{twice}");
    for limit in [json!("64"), json!(-1), json!(0)] {
        let mut order = start("limited", args("app.json"));
        order["max_tasks"] = limit;
        let refused = answer(Some(order));
        assert_eq!(refused["ok"], json!(false), "{refused}");
    }
    let unknown = answer(Some(json!({ "op": "restart", "id": "app" })));
    assert_eq!(unknown["ok"], json!(false), "{unknown}");
    let stopped = answer(Some(json!({ "op": "stop", "id": "app" })));
    assert_eq!(stopped, json!({ "id": "app", "ok": true, "stopped": true }));
    assert_eq!(answer(None), json!({ "id": "app", "exited": 137 }));

    // Arguments the server cannot run with end it, and the parent says so; the parent goes on.
    let bad = answer(Some(start("bad", json!(["serve", "x", "--no-such-flag"]))));
    assert_eq!(bad["ok"], json!(true), "{bad}");
    assert_eq!(answer(None), json!({ "id": "bad", "exited": 1 }));

    drop(orders);
    assert!(parent.wait().unwrap().success());
    let mut log = String::new();
    parent.stderr.take().unwrap().read_to_string(&mut log).unwrap();
    assert!(log.contains("[bad] unknown flag --no-such-flag"), "{log}");
    std::fs::remove_dir_all(&dir).unwrap();
}
