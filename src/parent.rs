//! `lyite parent`: one process loads a program once, and every server is made from it (`fork`) instead of being
//! started on its own. A server made this way shares the memory of what the parent loaded, ran and read, and adds
//! only its own program to it: many servers of programs built on one prelude cost one copy of the prelude.
//!
//! The parent takes orders on its standard input, one JSON object a line, and answers each on its standard output:
//!
//! - `{"op":"start","id":"a","args":["serve","<dir>","--program","<program.json>",...]}` makes a server from the
//!   parent and starts it with the arguments `lyite serve` takes. Optional: `"uid"` and `"gid"` to run it as
//!   (required when the parent runs as root, and never 0), `"max_tasks"` (a positive process limit it cannot raise), `"cwd"`,
//!   and `"env"` (an object of strings: the only variables it sees). Answer: `{"id":"a","ok":true,"pid":123}`.
//! - `{"op":"stop","id":"a"}` stops it. Answer: `{"id":"a","ok":true,"stopped":true}`.
//!
//! When a server ends, for any reason, the parent says so: `{"id":"a","exited":0}` (a signal is 128 plus its
//! number). What a server writes to its standard output and error is written to the parent's standard error, each
//! line after `[<id>] `. When the parent's standard input closes it stops every server and ends; a server whose
//! parent ends is stopped by the system.
//!
//! The parent never answers a request itself and never runs a server's program: a server's arguments are read, and
//! its program loaded, only once it runs as its own user.

use crate::server::ServeOptions;
use std::path::PathBuf;

/// What `lyite parent` loads before it makes any server.
#[derive(Default)]
pub struct Options {
    /// The program every server shares: the prelude the servers' programs are built on, or a program of its own
    /// whose prelude they share.
    pub program: Option<PathBuf>,
    /// What the shared program reads as `process.env` while it is loaded; each server gives it its own.
    pub program_env: serde_json::Value,
    /// Requests answered once before any server is made (a file holding `POST /logic/<entry>` or
    /// `PUT /shared/<name>` on its first line, then the body), so what a first render makes is made once, here.
    pub warm: Vec<PathBuf>,
    /// Read the whole shared program before any server is made, not only what loading and `warm` reached: a server
    /// then reads none of it itself. Worth it when the servers use most of the program; a parent of servers that each
    /// use a little of it holds more than they save.
    pub read_all: bool,
}

/// Reads a server's arguments, as `lyite serve` takes them, starting with `serve`.
pub type Parse<'a> = dyn Fn(&[String]) -> Result<ServeOptions, String> + 'a;

#[cfg(not(target_os = "linux"))]
pub fn run(_: &Options, _: &Parse) -> Result<(), String> {
    Err("lyite parent runs on Linux only".into())
}

#[cfg(target_os = "linux")]
pub use linux::run;

#[cfg(target_os = "linux")]
mod linux {
    use super::{Options, Parse};
    use crate::server::{serve_from, Base};
    use serde_json::{json, Value};
    use std::collections::HashMap;
    use std::io::Write;

    #[repr(C)]
    struct PollFd {
        fd: i32,
        events: i16,
        revents: i16,
    }

    #[repr(C)]
    struct RLimit {
        current: u64,
        max: u64,
    }

    extern "C" {
        fn fork() -> i32;
        fn poll(fds: *mut PollFd, count: u64, timeout: i32) -> i32;
        fn pipe2(fds: *mut i32, flags: i32) -> i32;
        fn dup2(from: i32, to: i32) -> i32;
        fn close(fd: i32) -> i32;
        fn read(fd: i32, buffer: *mut std::ffi::c_void, len: usize) -> isize;
        fn waitpid(pid: i32, status: *mut i32, options: i32) -> i32;
        fn kill(pid: i32, signal: i32) -> i32;
        fn setgroups(count: usize, groups: *const u32) -> i32;
        fn setgid(gid: u32) -> i32;
        fn setuid(uid: u32) -> i32;
        fn geteuid() -> u32;
        fn getpid() -> i32;
        fn getppid() -> i32;
        fn prctl(option: i32, a: u64, b: u64, c: u64, d: u64) -> i32;
        fn setrlimit(resource: i32, limit: *const RLimit) -> i32;
        fn open(path: *const std::ffi::c_char, flags: i32, ...) -> i32;
        fn chdir(path: *const std::ffi::c_char) -> i32;
        fn _exit(code: i32) -> !;
    }

    const POLLIN: i16 = 0x1;
    const O_RDWR: i32 = 0o2;
    const O_CLOEXEC: i32 = 0o2000000;
    const WNOHANG: i32 = 1;
    const SIGKILL: i32 = 9;
    const PR_SET_PDEATHSIG: i32 = 1;
    const RLIMIT_NPROC: i32 = 6;

    /// A server made from the parent: its process, and the pipe its output comes through (-1 once closed).
    struct Server {
        pid: i32,
        out: i32,
        line: Vec<u8>,
    }

    /// How a server is started: what the order names.
    struct Start {
        id: String,
        args: Vec<String>,
        uid: Option<u32>,
        gid: Option<u32>,
        max_tasks: Option<u64>,
        cwd: Option<String>,
        env: Vec<(String, String)>,
    }

    pub fn run(options: &Options, parse: &Parse) -> Result<(), String> {
        let program = options
            .program
            .as_ref()
            .ok_or("lyite parent needs --program, the program every server shares")?;
        let base = Base::load(program, &options.program_env, &options.warm, options.read_all)?;
        let mut servers: HashMap<String, Server> = HashMap::new();
        let mut input: Vec<u8> = Vec::new();
        say(&json!({"ready": true, "pid": unsafe { getpid() }}));
        loop {
            let ids: Vec<String> = servers
                .iter()
                .filter(|(_, s)| s.out >= 0)
                .map(|(id, _)| id.clone())
                .collect();
            let mut fds: Vec<PollFd> = std::iter::once(0)
                .chain(ids.iter().map(|id| servers[id].out))
                .map(|fd| PollFd {
                    fd,
                    events: POLLIN,
                    revents: 0,
                })
                .collect();
            // A second at most, so a server that ended is reported even while nothing is written.
            let ready = unsafe { poll(fds.as_mut_ptr(), fds.len() as u64, 1000) };
            if ready > 0 {
                if fds[0].revents != 0 {
                    let mut buffer = [0u8; 65536];
                    let n = unsafe { read(0, buffer.as_mut_ptr().cast(), buffer.len()) };
                    if n <= 0 && !interrupted(n) {
                        stop_all(&mut servers);
                        return Ok(());
                    }
                    input.extend_from_slice(&buffer[..n.max(0) as usize]);
                    while let Some(end) = input.iter().position(|&b| b == b'\n') {
                        let line: Vec<u8> = input.drain(..=end).collect();
                        if line.iter().all(u8::is_ascii_whitespace) {
                            continue;
                        }
                        let answer = order(&line, &base, parse, &mut servers);
                        say(&answer);
                    }
                }
                for (at, id) in ids.iter().enumerate() {
                    if fds[at + 1].revents != 0 {
                        if let Some(server) = servers.get_mut(id) {
                            forward(id, server);
                        }
                    }
                }
            }
            reap(&mut servers);
        }
    }

    fn interrupted(n: isize) -> bool {
        n < 0 && std::io::Error::last_os_error().kind() == std::io::ErrorKind::Interrupted
    }

    fn say(answer: &Value) {
        let mut out = std::io::stdout().lock();
        let _ = writeln!(out, "{answer}");
        let _ = out.flush();
    }

    fn order(line: &[u8], base: &Base, parse: &Parse, servers: &mut HashMap<String, Server>) -> Value {
        let order: Value = match serde_json::from_slice(line) {
            Ok(order) => order,
            Err(error) => return json!({"ok": false, "error": format!("not an order: {error}")}),
        };
        let id = order["id"].as_str().unwrap_or_default().to_string();
        let answer = match order["op"].as_str() {
            Some("start") => read_start(&order)
                .and_then(|start| start_server(start, base, parse, servers))
                .map(|pid| json!({"pid": pid})),
            Some("stop") => {
                Ok(json!({"stopped": servers.get(&id).is_some_and(|s| unsafe { kill(s.pid, SIGKILL) } == 0)}))
            }
            other => Err(format!("unknown op {other:?}: start or stop")),
        };
        match answer {
            Ok(mut answer) => {
                answer["id"] = json!(id);
                answer["ok"] = json!(true);
                answer
            }
            Err(error) => json!({"id": id, "ok": false, "error": error}),
        }
    }

    fn read_start(order: &Value) -> Result<Start, String> {
        let id = order["id"]
            .as_str()
            .filter(|id| !id.is_empty() && !id.contains(['\n', '\r']))
            .ok_or("a start needs an id")?;
        let args = order["args"]
            .as_array()
            .and_then(|args| {
                args.iter()
                    .map(|a| a.as_str().map(str::to_string))
                    .collect::<Option<Vec<_>>>()
            })
            .filter(|args| args.first().is_some_and(|a| a == "serve"))
            .ok_or("a start needs args: [\"serve\", <dir>, flags...]")?;
        let id_of = |key: &str| -> Result<Option<u32>, String> {
            match &order[key] {
                Value::Null => Ok(None),
                value => value
                    .as_u64()
                    .and_then(|n| u32::try_from(n).ok())
                    .map(Some)
                    .ok_or(format!("{key} must be a number")),
            }
        };
        let env = match &order["env"] {
            Value::Null => Vec::new(),
            Value::Object(env) => env
                .iter()
                .map(|(k, v)| {
                    v.as_str()
                        .map(|v| (k.clone(), v.to_string()))
                        .ok_or(format!("env.{k} must be a string"))
                })
                .collect::<Result<_, _>>()?,
            _ => return Err("env must be an object of strings".into()),
        };
        Ok(Start {
            id: id.to_string(),
            args,
            uid: id_of("uid")?,
            gid: id_of("gid")?,
            // A limit that is not a positive number is refused, never read as no limit.
            max_tasks: match &order["max_tasks"] {
                Value::Null => None,
                value => Some(
                    value
                        .as_u64()
                        .filter(|n| *n > 0)
                        .ok_or("max_tasks must be a positive number")?,
                ),
            },
            cwd: order["cwd"].as_str().map(str::to_string),
            env,
        })
    }

    fn start_server(
        start: Start,
        base: &Base,
        parse: &Parse,
        servers: &mut HashMap<String, Server>,
    ) -> Result<i32, String> {
        if servers.contains_key(&start.id) {
            return Err(format!("{} is running: stop it first", start.id));
        }
        // Checked here so an order that could never run is refused at once rather than ended by the server.
        if unsafe { geteuid() } == 0 && (start.uid.unwrap_or(0) == 0 || start.gid.unwrap_or(0) == 0) {
            return Err("the parent runs as root: a server needs a uid and a gid other than 0".into());
        }
        let mut pipe = [-1i32; 2];
        if unsafe { pipe2(pipe.as_mut_ptr(), O_CLOEXEC) } != 0 {
            return Err(format!("pipe: {}", std::io::Error::last_os_error()));
        }
        let _ = std::io::stdout().flush();
        let _ = std::io::stderr().flush();
        // Made before the fork: the new process allocates nothing it does not need.
        let others: Vec<i32> = std::iter::once(pipe[0])
            .chain(servers.values().map(|s| s.out).filter(|fd| *fd >= 0))
            .collect();
        let parent = unsafe { getpid() };
        let pid = unsafe { fork() };
        if pid < 0 {
            let error = std::io::Error::last_os_error();
            unsafe {
                close(pipe[0]);
                close(pipe[1]);
            }
            return Err(format!("fork: {error}"));
        }
        if pid == 0 {
            become_server(&start, pipe[1], &others, parent, base, parse);
        }
        unsafe { close(pipe[1]) };
        servers.insert(
            start.id,
            Server {
                pid,
                out: pipe[0],
                line: Vec::new(),
            },
        );
        Ok(pid)
    }

    /// The new process: it takes the user and limits of the order, then serves. It never returns.
    fn become_server(start: &Start, out: i32, others: &[i32], parent: i32, base: &Base, parse: &Parse) -> ! {
        // Before anything is allocated: the pages the parent wrote stay shared.
        crate::alloc::start_afresh();
        let code = match take_identity(start, out, others, parent) {
            Ok(()) => match parse(&start.args).and_then(|options| serve_from(base, options)) {
                Ok(()) => 0,
                Err(message) => {
                    eprintln!("{message}");
                    1
                }
            },
            Err(message) => {
                eprintln!("lyite parent: {} not started: {message}", start.id);
                126
            }
        };
        let _ = std::io::stderr().flush();
        unsafe { _exit(code) }
    }

    fn take_identity(start: &Start, out: i32, others: &[i32], parent: i32) -> Result<(), String> {
        let failed = |what: &str| format!("{what}: {}", std::io::Error::last_os_error());
        unsafe {
            // Output goes to the parent and nothing is read. The other servers' output is not this one's to read;
            // what the shared program holds open (its files) stays, since the program is read through it.
            let null = open(c"/dev/null".as_ptr(), O_RDWR);
            if null < 0 || dup2(null, 0) < 0 || dup2(out, 1) < 0 || dup2(out, 2) < 0 {
                return Err(failed("output"));
            }
            for fd in others.iter().copied().chain([null, out]) {
                close(fd);
            }
            // The process limit first (a user may only lower it later), then groups, gid and uid, in that order: a
            // process that gives up its uid first can no longer change its gid.
            if let Some(n) = start.max_tasks {
                if setrlimit(RLIMIT_NPROC, &RLimit { current: n, max: n }) != 0 {
                    return Err(failed("process limit"));
                }
            }
            let root = geteuid() == 0;
            if let Some(gid) = start.gid {
                if (root && setgroups(0, std::ptr::null()) != 0) || setgid(gid) != 0 {
                    return Err(failed("gid"));
                }
            }
            if let Some(uid) = start.uid {
                if setuid(uid) != 0 {
                    return Err(failed("uid"));
                }
            }
            if root && setuid(0) == 0 {
                return Err("root could be taken back".into());
            }
            // Ends with the parent (set after the user change, which clears it); a parent already gone ends it now.
            if prctl(PR_SET_PDEATHSIG, SIGKILL as u64, 0, 0, 0) != 0 {
                return Err(failed("parent death signal"));
            }
            if getppid() != parent {
                return Err("the parent ended".into());
            }
            if let Some(dir) = &start.cwd {
                let dir = std::ffi::CString::new(dir.as_str()).map_err(|_| "cwd holds a NUL")?;
                if chdir(dir.as_ptr()) != 0 {
                    return Err(failed("cwd"));
                }
            }
        }
        // The process has one thread here, so nothing reads the environment while it is changed.
        for (key, _) in std::env::vars_os() {
            std::env::remove_var(key);
        }
        for (key, value) in &start.env {
            std::env::set_var(key, value);
        }
        Ok(())
    }

    /// Writes what a server wrote, a whole line at a time.
    fn forward(id: &str, server: &mut Server) {
        let mut buffer = [0u8; 65536];
        let n = unsafe { read(server.out, buffer.as_mut_ptr().cast(), buffer.len()) };
        if n <= 0 {
            if interrupted(n) {
                return;
            }
            unsafe { close(server.out) };
            server.out = -1;
            flush_line(id, server);
            return;
        }
        server.line.extend_from_slice(&buffer[..n as usize]);
        let mut err = std::io::stderr().lock();
        while let Some(end) = server.line.iter().position(|&b| b == b'\n') {
            let line: Vec<u8> = server.line.drain(..=end).collect();
            let _ = write!(err, "[{id}] ");
            let _ = err.write_all(&line);
        }
        // A server that writes without ending its lines is not held to them for ever.
        if server.line.len() > 65536 {
            drop(err);
            flush_line(id, server);
        }
    }

    fn flush_line(id: &str, server: &mut Server) {
        if !server.line.is_empty() {
            let mut err = std::io::stderr().lock();
            let _ = write!(err, "[{id}] ");
            let _ = err.write_all(&server.line);
            let _ = writeln!(err);
            server.line.clear();
        }
    }

    /// Reports every server that ended, once its output is read to the end.
    fn reap(servers: &mut HashMap<String, Server>) {
        loop {
            let mut status = 0i32;
            let pid = unsafe { waitpid(-1, &mut status, WNOHANG) };
            if pid <= 0 {
                return;
            }
            let Some(id) = servers.iter().find(|(_, s)| s.pid == pid).map(|(id, _)| id.clone()) else {
                continue;
            };
            let mut server = servers.remove(&id).expect("found above");
            while server.out >= 0 {
                forward(&id, &mut server);
            }
            let code = if status & 0x7f == 0 {
                (status >> 8) & 0xff
            } else {
                128 + (status & 0x7f)
            };
            say(&json!({"id": id, "exited": code}));
        }
    }

    fn stop_all(servers: &mut HashMap<String, Server>) {
        for server in servers.values() {
            unsafe { kill(server.pid, SIGKILL) };
        }
        for server in servers.values() {
            let mut status = 0;
            unsafe { waitpid(server.pid, &mut status, 0) };
        }
        servers.clear();
    }
}
