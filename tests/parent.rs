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

/// Servers made from one parent share what it loaded, never its random numbers: each draws its own `Math.random()`.
#[test]
fn servers_made_from_one_parent_draw_their_own_random_numbers() {
    let dir = std::env::temp_dir().join(format!("lyite-parent-random-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let random = json!({ "k": "call", "f": { "k": "get", "o": { "k": "global", "n": "Math" }, "p": { "k": "lit", "v": "random" }, "opt": false, "chain": false }, "a": [] });
    let program = json!({ "version": 1, "entries": { "draw": "p#draw@0" }, "globals": { "p#draw@0": { "fn": { "params": [], "body": [{ "k": "ret", "v": random }] } } } });
    std::fs::write(dir.join("program.json"), program.to_string()).unwrap();
    std::fs::write(dir.join("warm"), "POST /logic/draw\n{\"args\":[]}").unwrap();
    let mut parent = Command::new(env!("CARGO_BIN_EXE_lyite"))
        .args(["parent", "--program"])
        .arg(dir.join("program.json"))
        .arg("--warm")
        .arg(dir.join("warm"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let mut orders = parent.stdin.take().unwrap();
    let mut answers = BufReader::new(parent.stdout.take().unwrap()).lines();
    assert_eq!(
        serde_json::from_str::<Value>(&answers.next().unwrap().unwrap()).unwrap()["ready"],
        json!(true)
    );
    let root = unsafe { geteuid() } == 0;
    if root {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o777)).unwrap();
    }
    let mut drawn = Vec::new();
    for id in ["a", "b"] {
        let socket = dir.join(format!("{id}.sock")).to_string_lossy().to_string();
        let mut order = json!({ "op": "start", "id": id, "args": ["serve", dir.join("none"), "--program", dir.join("program.json"), "--listen", format!("unix:{socket}")] });
        if root {
            order["uid"] = json!(65534);
            order["gid"] = json!(65534);
        }
        writeln!(orders, "{order}").unwrap();
        let started: Value = serde_json::from_str(&answers.next().unwrap().unwrap()).unwrap();
        assert_eq!(started["ok"], json!(true), "{started}");
        let response = post(&socket, "/logic/draw", r#"{"args":[]}"#);
        drawn.push(response.rsplit("\r\n\r\n").next().unwrap().to_string());
    }
    assert_ne!(drawn[0], drawn[1], "two servers drew the same number: {drawn:?}");
    drop(orders);
    parent.wait().unwrap();
    std::fs::remove_dir_all(&dir).unwrap();
}

/// A program added to the shared one is read by the parent and shared by every server whose program declares its parts
/// the same; a server whose program declares one of them otherwise is loaded on its own, and both answer.
#[test]
fn a_program_added_to_the_parent_is_shared_by_servers_that_declare_its_parts_the_same() {
    let dir = std::env::temp_dir().join(format!("lyite-parent-add-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let call = |name: &str| json!({ "k": "call", "f": { "k": "ref", "id": name }, "a": [] });
    let returns = |v: Value| json!({ "fn": { "params": [], "body": [{ "k": "ret", "v": v }] } });
    let write = |name: &str, program: Value| std::fs::write(dir.join(name), program.to_string()).unwrap();
    let part = |word: &str| returns(json!({ "k": "lit", "v": word }));
    write(
        "prelude.json",
        json!({ "version": 1, "entries": { "ready": "p#ready@0" }, "globals": { "p#ready@0": part("ready") } }),
    );
    write(
        "shared.json",
        json!({ "version": 1, "link": "prelude.json", "entries": {}, "globals": { "lib#word@0": part("shared") } }),
    );
    let site = |word: &str| {
        json!({ "version": 1, "link": "prelude.json", "entries": { "hello": "s#hello@0" },
                "globals": { "lib#word@0": part(word), "s#hello@0": returns(call("lib#word@0")) } })
    };
    write("same.json", site("shared"));
    write("other.json", site("its own"));
    std::fs::write(dir.join("warm"), "POST /logic/ready\n{\"args\":[]}").unwrap();
    let root = unsafe { geteuid() } == 0;
    let mut command = Command::new(env!("CARGO_BIN_EXE_lyite"));
    command
        .args(["parent", "--program"])
        .arg(dir.join("prelude.json"))
        .arg("--add")
        .arg(dir.join("shared.json"))
        .arg("--warm")
        .arg(dir.join("warm"));
    if root {
        // A parent started as root runs no added program unless it is confined to its servers' users.
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o777)).unwrap();
        command.args(["--as", "65533:65533", "--server-users", "65534:65534"]);
    }
    let mut parent = command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut orders = parent.stdin.take().unwrap();
    let mut answers = BufReader::new(parent.stdout.take().unwrap()).lines();
    let mut next = || -> Value { serde_json::from_str(&answers.next().unwrap().unwrap()).unwrap() };
    assert_eq!(next()["ready"], json!(true));
    let mut said = Vec::new();
    for (id, program) in [("same", "same.json"), ("other", "other.json")] {
        let socket = dir.join(format!("{id}.sock")).to_string_lossy().to_string();
        let mut order = json!({ "op": "start", "id": id,
            "args": ["serve", dir.join("none"), "--program", dir.join(program), "--listen", format!("unix:{socket}")] });
        if root {
            order["uid"] = json!(65534);
            order["gid"] = json!(65534);
        }
        writeln!(orders, "{order}").unwrap();
        let started = next();
        assert_eq!(started["ok"], json!(true), "{started}");
        said.push(
            post(&socket, "/logic/hello", r#"{"args":[]}"#)
                .rsplit("\r\n\r\n")
                .next()
                .unwrap()
                .to_string(),
        );
    }
    assert_eq!(said, ["shared", "its own"]);
    drop(orders);
    parent.wait().unwrap();
    let mut log = String::new();
    parent.stderr.take().unwrap().read_to_string(&mut log).unwrap();
    assert!(!log.contains("same.json on its own"), "{log}");
    assert!(log.contains("other.json on its own"), "{log}");
    std::fs::remove_dir_all(&dir).unwrap();
}

/// What `/proc/<pid>/status` says under `key`.
fn status(pid: u64, key: &str) -> String {
    std::fs::read_to_string(format!("/proc/{pid}/status"))
        .unwrap()
        .lines()
        .find_map(|l| l.strip_prefix(&format!("{key}:")).map(|v| v.trim().to_string()))
        .unwrap_or_default()
}

/// A parent started as root and confined (`--as`, `--server-users`) runs as its own user with only the right to become
/// its servers' users; it starts a server only as one of them, the server keeps no capability, and the parent can still
/// stop it. As root it refuses to run an added program unconfined. Needs root: elsewhere it only checks the refusal of
/// flags that need it.
#[test]
fn a_confined_parent_becomes_only_its_servers_users() {
    let dir = std::env::temp_dir().join(format!("lyite-parent-confined-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let returns = |v: Value| json!({ "fn": { "params": [], "body": [{ "k": "ret", "v": v }] } });
    std::fs::write(
        dir.join("prelude.json"),
        json!({ "version": 1, "entries": { "ready": "p#ready@0" }, "globals": { "p#ready@0": returns(json!({ "k": "lit", "v": "ready" })) } }).to_string(),
    )
    .unwrap();
    std::fs::write(
        dir.join("added.json"),
        json!({ "version": 1, "link": "prelude.json", "entries": { "word": "a#word@0" }, "globals": { "a#word@0": returns(json!({ "k": "lit", "v": "added" })) } }).to_string(),
    )
    .unwrap();
    std::fs::write(dir.join("warm"), "POST /logic/word\n{\"args\":[]}").unwrap();
    let parent = |extra: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_lyite"))
            .args(["parent", "--program"])
            .arg(dir.join("prelude.json"))
            .arg("--add")
            .arg(dir.join("added.json"))
            .arg("--warm")
            .arg(dir.join("warm"))
            .args(extra)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap()
    };
    let refused = |extra: &[&str]| {
        let out = parent(extra).wait_with_output().unwrap();
        assert!(!out.status.success());
        String::from_utf8_lossy(&out.stderr).to_string()
    };
    assert!(refused(&["--server-users", "65534:65534"]).contains("--server-users is for a parent with --as"));
    assert!(refused(&["--as", "65533:65533"]).contains("--as needs --server-users"));
    if unsafe { geteuid() } != 0 {
        assert!(refused(&["--as", "65533:65533", "--server-users", "65534:65534"])
            .contains("needs the parent started as root"));
        std::fs::remove_dir_all(&dir).unwrap();
        return;
    }
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o777)).unwrap();
    assert!(refused(&[]).contains("runs no added program"));
    assert!(refused(&["--as", "65534:65534", "--server-users", "65534:65534"])
        .contains("names a user or group of a server"));
    let mut confined = parent(&["--as", "65533:65533", "--server-users", "65534:65534"]);
    let mut orders = confined.stdin.take().unwrap();
    let mut answers = BufReader::new(confined.stdout.take().unwrap()).lines();
    let mut next = || -> Value { serde_json::from_str(&answers.next().unwrap().unwrap()).unwrap() };
    let ready = next();
    assert_eq!(ready["ready"], json!(true), "{ready}");
    let pid = ready["pid"].as_u64().unwrap();
    assert_eq!(status(pid, "Uid"), "65533\t65533\t65533\t65533");
    assert_eq!(status(pid, "Groups"), "");
    // CAP_SETGID and CAP_SETUID, and nothing else, even in the bounding set; in effect only while it changes user.
    assert_eq!(status(pid, "CapEff"), "0000000000000000");
    assert_eq!(status(pid, "CapPrm"), "00000000000000c0");
    assert_eq!(status(pid, "CapBnd"), "00000000000000c0");
    assert_eq!(status(pid, "NoNewPrivs"), "1");
    assert_eq!(status(pid, "Seccomp"), "2");
    let socket = dir.join("s.sock").to_string_lossy().to_string();
    let start = |id: &str, uid: u32| {
        json!({ "op": "start", "id": id, "uid": uid, "gid": uid,
        "args": ["serve", dir.join("none"), "--program", dir.join("added.json"), "--listen", format!("unix:{socket}")] })
    };
    writeln!(orders, "{}", start("stranger", 65532)).unwrap();
    let answer = next();
    assert_eq!(answer["ok"], json!(false), "{answer}");
    writeln!(orders, "{}", start("s", 65534)).unwrap();
    let answer = next();
    assert_eq!(answer["ok"], json!(true), "{answer}");
    let server = answer["pid"].as_u64().unwrap();
    assert!(post(&socket, "/logic/word", r#"{"args":[]}"#).ends_with("added"));
    assert_eq!(status(server, "Uid"), "65534\t65534\t65534\t65534");
    assert_eq!(status(server, "CapEff"), "0000000000000000");
    assert_eq!(status(server, "CapPrm"), "0000000000000000");
    writeln!(orders, "{}", json!({ "op": "stop", "id": "s" })).unwrap();
    let answer = next();
    assert_eq!(answer["stopped"], json!(true), "{answer}");
    drop(orders);
    confined.wait().unwrap();
    std::fs::remove_dir_all(&dir).unwrap();
}

/// The parent of a group of servers is made from the parent, confined to the group's users before it reads what it
/// adds: its servers are made from it, share what it added and ran, and run as the group's users only; the parent
/// makes no server as one of them, and ending the group ends its servers. Needs root: elsewhere a group is refused.
#[test]
fn a_group_is_made_from_the_parent_and_confined_to_its_servers_users() {
    let dir = std::env::temp_dir().join(format!("lyite-parent-group-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let returns = |v: Value| json!({ "fn": { "params": [], "body": [{ "k": "ret", "v": v }] } });
    std::fs::write(
        dir.join("prelude.json"),
        json!({ "version": 1, "entries": { "ready": "p#ready@0" }, "globals": { "p#ready@0": returns(json!({ "k": "lit", "v": "ready" })) } }).to_string(),
    )
    .unwrap();
    std::fs::write(
        dir.join("added.json"),
        json!({ "version": 1, "link": "prelude.json", "entries": { "word": "a#word@0" }, "globals": { "a#word@0": returns(json!({ "k": "lit", "v": "added" })) } }).to_string(),
    )
    .unwrap();
    std::fs::write(dir.join("warm"), "POST /logic/word\n{\"args\":[]}").unwrap();
    let mut parent = Command::new(env!("CARGO_BIN_EXE_lyite"))
        .args(["parent", "--program"])
        .arg(dir.join("prelude.json"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut orders = parent.stdin.take().unwrap();
    let mut answers = BufReader::new(parent.stdout.take().unwrap()).lines();
    let ready: Value = serde_json::from_str(&answers.next().unwrap().unwrap()).unwrap();
    assert_eq!(ready["ready"], json!(true), "{ready}");
    let mut ask = |order: Value| -> Value {
        writeln!(orders, "{order}").unwrap();
        loop {
            let said: Value = serde_json::from_str(&answers.next().unwrap().unwrap()).unwrap();
            if said.get("exited").is_none() {
                return said;
            }
        }
    };
    let group = json!({ "op": "group", "id": "g", "as": "65531:65531", "servers": ["65532:65532"],
        "add": [dir.join("added.json")], "warm": [dir.join("warm")] });
    if unsafe { geteuid() } != 0 {
        let refused = ask(group);
        assert_eq!(refused["ok"], json!(false));
        assert!(
            refused["error"]
                .as_str()
                .unwrap()
                .contains("a group needs the parent started as root"),
            "{refused}"
        );
        drop(orders);
        parent.wait().unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
        return;
    }
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o777)).unwrap();
    let made = ask(group);
    assert_eq!(made["ok"], json!(true), "{made}");
    let group_pid = made["pid"].as_u64().unwrap();
    assert_eq!(status(group_pid, "Uid"), "65531\t65531\t65531\t65531");
    assert_eq!(status(group_pid, "CapEff"), "0000000000000000");
    assert_eq!(status(group_pid, "CapPrm"), "00000000000000c0");
    assert_eq!(status(group_pid, "Seccomp"), "2");
    let socket = dir.join("g.sock").to_string_lossy().to_string();
    let start = |uid: u32| {
        json!({ "op": "start", "id": "s", "uid": uid, "gid": uid,
        "args": ["serve", dir.join("none"), "--program", dir.join("added.json"), "--listen", format!("unix:{socket}")] })
    };
    let mut by_parent = start(65532);
    let refused = ask(by_parent.clone());
    assert_eq!(
        refused["ok"],
        json!(false),
        "the parent makes no server as a group's user: {refused}"
    );
    let mut stranger = start(65530);
    stranger["group"] = json!("g");
    assert_eq!(
        ask(stranger)["ok"],
        json!(false),
        "a group makes servers as its users only"
    );
    by_parent["group"] = json!("g");
    let server = ask(by_parent);
    assert_eq!(server["ok"], json!(true), "{server}");
    let server_pid = server["pid"].as_u64().unwrap();
    assert!(post(&socket, "/logic/word", r#"{"args":[]}"#).ends_with("added"));
    assert_eq!(status(server_pid, "PPid"), group_pid.to_string());
    assert_eq!(status(server_pid, "Uid"), "65532\t65532\t65532\t65532");
    assert_eq!(status(server_pid, "CapEff"), "0000000000000000");
    assert_eq!(ask(json!({ "op": "stop", "id": "g" }))["stopped"], json!(true));
    // Ended: gone, or a zombie no one has collected yet.
    let running = || {
        std::fs::read_to_string(format!("/proc/{server_pid}/status"))
            .is_ok_and(|s| !s.lines().any(|l| l.starts_with("State:") && l.contains('Z')))
    };
    for _ in 0..100 {
        if !running() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    assert!(!running(), "the group's server ended with it");
    drop(orders);
    parent.wait().unwrap();
    std::fs::remove_dir_all(&dir).unwrap();
}
