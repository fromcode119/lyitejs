//! `lyite parent`: one process loads a program once, and every server is made from it (`fork`) instead of being
//! started on its own. A server made this way shares the memory of what the parent loaded, ran and read, and adds
//! only its own program to it: many servers of programs built on one prelude cost one copy of the prelude.
//!
//! Programs that many servers' programs are made of in part (the same libraries, the same components) can be added to
//! the shared one (`--add`): the parent reads them whole, and a server whose program declares a part of them, the
//! same, shares what the parent read instead of reading it again. A server whose program declares such a part
//! otherwise, as one built from another version of it does, is loaded on its own. A warm request may run what was
//! added, so that every server shares what running it made, too; a parent started as root does that only confined to
//! its servers' users (`--as`, `--server-users`, [`crate::confine`]), since it runs code each of them runs anyway.
//!
//! The parent takes orders on its standard input, one JSON object a line, and answers each on its standard output:
//!
//! - `{"op":"start","id":"a","args":["serve","<dir>","--program","<program.json>",...]}` makes a server from the
//!   parent and starts it with the arguments `lyite serve` takes. Optional: `"uid"` and `"gid"` to run it as
//!   (required when the parent runs as root, and never 0), `"max_tasks"` (a positive process limit it cannot raise), `"cwd"`,
//!   and `"env"` (an object of strings: the only variables it sees). Answer: `{"id":"a","ok":true,"pid":123}`.
//! - `{"op":"stop","id":"a"}` stops it. Answer: `{"id":"a","ok":true,"stopped":true}`.
//! - `{"op":"group","id":"g","as":"<uid>:<gid>","servers":["<uid>:<gid>",...],"add":[...],"warm":[...]}`, to a parent
//!   started as root and not confined, makes a parent of a group of servers from this one: it is confined to `as` and
//!   `servers` ([`crate::confine`]) before it reads anything, then adds the programs of `add` to what it shares with
//!   this one and answers the requests of `warm` (as `--add` and `--warm`). Servers of programs that use what it added
//!   share it, and still share what this parent loaded. Answer: `{"id":"g","ok":true,"pid":123}` once it is ready.
//!   A `start` or `stop` with `"group":"g"` is then its: it makes the server as one of the group's users only. No
//!   server is made here as one of a group's users. `{"op":"stop","id":"g"}` ends the group with its servers.
//!
//! When a server ends, for any reason, the parent says so: `{"id":"a","exited":0}` (a signal is 128 plus its
//! number). What a server writes to its standard output and error is written to the parent's standard error, each
//! line after `[<id>] `. When the parent's standard input closes it stops every server and ends; a server whose
//! parent ends is stopped by the system.
//!
//! The parent never answers a request itself and never runs a server's program: a server's arguments are read, and
//! its program loaded, only once it runs as its own user. A confined parent's servers also give up the capabilities
//! it kept to become them.

use crate::server::ServeOptions;
use std::path::PathBuf;

/// What `lyite parent` loads before it makes any server.
#[derive(Default)]
pub struct Options {
    /// The program every server shares: the prelude the servers' programs are built on, or a program of its own
    /// whose prelude they share.
    pub program: Option<PathBuf>,
    /// Programs added to the shared one, each built on what is loaded before it (its prelude): read whole before any
    /// server is made, and run here only by `warm`. A server whose program declares a part one of them declares, the same,
    /// shares it instead of reading its own; one that declares such a part otherwise is loaded on its own.
    pub add: Vec<PathBuf>,
    /// What the shared program reads as `process.env` while it is loaded; each server gives it its own.
    pub program_env: serde_json::Value,
    /// Requests answered once before any server is made (a file holding `POST /logic/<entry>` or
    /// `PUT /shared/<name>` on its first line, then the body), so what a first render makes is made once, here.
    pub warm: Vec<PathBuf>,
    /// The user the parent becomes before it loads anything, keeping only the right to become one of
    /// [`Options::server_users`] ([`crate::confine`]). Required to run what `add` added (`warm`) in a parent started
    /// as root.
    pub as_user: Option<crate::confine::Ids>,
    /// The users a confined parent may start servers as, and the only ones it can become.
    pub server_users: Vec<crate::confine::Ids>,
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
        fn write(fd: i32, buffer: *const std::ffi::c_void, len: usize) -> isize;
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
        /// The user it runs as, which a confined parent takes to signal it, and its group.
        uid: Option<u32>,
        gid: Option<u32>,
    }

    /// Stops a server. A confined parent may signal only its own user's processes, so it takes the server's user for
    /// the signal and then its own back ([`crate::confine`] lets it take both).
    fn stop(server: &Server, confined: Option<&Confined>) -> bool {
        match (confined, server.uid) {
            (Some(c), Some(uid)) => {
                crate::confine::as_user(uid, c.me.uid, || unsafe { kill(server.pid, SIGKILL) == 0 })
            }
            _ => unsafe { kill(server.pid, SIGKILL) == 0 },
        }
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
        match options.as_user {
            Some(me) => {
                if options.server_users.is_empty() {
                    return Err("--as needs --server-users, the users its servers run as".into());
                }
                crate::confine::confine(me, &options.server_users)?;
            }
            None if !options.server_users.is_empty() => return Err("--server-users is for a parent with --as".into()),
            // Warm requests run after the added programs are loaded, and may run them: as root, never.
            None if unsafe { geteuid() } == 0 && !options.add.is_empty() && !options.warm.is_empty() => {
                return Err("a parent started as root runs no added program: give --as and --server-users".into())
            }
            None => {}
        }
        let confined = options.as_user.map(|me| Confined {
            me,
            servers: options.server_users.clone(),
        });
        let base = Base::load(
            program,
            &options.add,
            &options.program_env,
            &options.warm,
            options.read_all,
        )?;
        serve_orders(&base, parse, confined.as_ref())
    }

    /// Says the parent is ready, then answers orders until its standard input closes.
    fn serve_orders(base: &Base, parse: &Parse, confined: Option<&Confined>) -> Result<(), String> {
        let mut servers: HashMap<String, Server> = HashMap::new();
        let mut groups: HashMap<String, Group> = HashMap::new();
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
                        stop_all(&mut servers, confined);
                        end_groups(&mut groups);
                        return Ok(());
                    }
                    input.extend_from_slice(&buffer[..n.max(0) as usize]);
                    while let Some(end) = input.iter().position(|&b| b == b'\n') {
                        let line: Vec<u8> = input.drain(..=end).collect();
                        if line.iter().all(u8::is_ascii_whitespace) {
                            continue;
                        }
                        let answer = order(&line, base, parse, &mut servers, &mut groups, confined);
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
            reap(&mut servers, &mut groups);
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

    /// A parent confined to its servers' users ([`crate::confine`]).
    struct Confined {
        me: crate::confine::Ids,
        servers: Vec<crate::confine::Ids>,
    }

    fn order(
        line: &[u8],
        base: &Base,
        parse: &Parse,
        servers: &mut HashMap<String, Server>,
        groups: &mut HashMap<String, Group>,
        confined: Option<&Confined>,
    ) -> Value {
        let order: Value = match serde_json::from_slice(line) {
            Ok(order) => order,
            Err(error) => return json!({"ok": false, "error": format!("not an order: {error}")}),
        };
        let id = order["id"].as_str().unwrap_or_default().to_string();
        if let Some(name) = order["group"].as_str() {
            return match groups.get_mut(name) {
                Some(group) => group.ask(&order, &id).unwrap_or_else(|error| {
                    // A group that does not answer in time is ended: this parent never waits on one for long.
                    if let Some(group) = groups.remove(name) {
                        group.end();
                    }
                    json!({"id": id, "ok": false, "error": error})
                }),
                None => json!({"id": id, "ok": false, "error": format!("no group {name}")}),
            };
        }
        let answer = match order["op"].as_str() {
            Some("start") => read_start(&order)
                .and_then(|start| {
                    if groups.values().any(|g| {
                        g.users
                            .iter()
                            .any(|u| Some(u.uid) == start.uid || Some(u.gid) == start.gid)
                    }) {
                        return Err("that user is a group's: a group makes its servers".into());
                    }
                    start_server(start, base, parse, servers, confined)
                })
                .map(|pid| json!({"pid": pid})),
            Some("stop") => match groups.remove(&id) {
                Some(group) => {
                    group.end();
                    Ok(json!({"stopped": true}))
                }
                None => Ok(json!({"stopped": servers.get(&id).is_some_and(|s| stop(s, confined))})),
            },
            Some("group") => match confined {
                Some(_) => Err("a confined parent makes no group".into()),
                None => read_group(&order)
                    .and_then(|order| make_group(order, base, parse, servers, groups))
                    .map(|pid| json!({"pid": pid})),
            },
            other => Err(format!("unknown op {other:?}: start, stop or group")),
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

    /// How long a group may take to load and answer its warm requests, and to answer an order.
    const GROUP_READY: i32 = 60_000;
    const GROUP_ANSWER: i32 = 5_000;

    /// A parent of a group of servers, made from this one: the pipes its orders go to and its answers come from.
    struct Group {
        pid: i32,
        to: i32,
        from: i32,
        input: Vec<u8>,
        /// The group's own user and its servers' users: no server is made here as one of them.
        users: Vec<crate::confine::Ids>,
    }

    impl Group {
        /// Sends `order` and returns the group's answer to it. Anything else it says (a server that ended) is not
        /// passed on: what it answers cannot be taken for an answer of this parent's.
        fn ask(&mut self, order: &Value, id: &str) -> Result<Value, String> {
            let mut order = order.clone();
            if let Some(fields) = order.as_object_mut() {
                fields.remove("group");
            }
            let mut line = order.to_string().into_bytes();
            line.push(b'\n');
            if !write_all(self.to, &line) {
                return Err("the group does not take orders".into());
            }
            self.answer(|said| said["id"] == id && said.get("exited").is_none(), GROUP_ANSWER)
        }

        /// The next line the group says that `wanted` takes, within `within` milliseconds.
        fn answer(&mut self, wanted: impl Fn(&Value) -> bool, within: i32) -> Result<Value, String> {
            let deadline = std::time::Instant::now() + std::time::Duration::from_millis(within as u64);
            loop {
                while let Some(end) = self.input.iter().position(|&b| b == b'\n') {
                    let line: Vec<u8> = self.input.drain(..=end).collect();
                    if let Ok(said) = serde_json::from_slice::<Value>(&line) {
                        if wanted(&said) {
                            return Ok(said);
                        }
                    }
                }
                if self.input.len() > 1 << 20 {
                    return Err("the group says too much".into());
                }
                let left = deadline
                    .saturating_duration_since(std::time::Instant::now())
                    .as_millis() as i32;
                if left <= 0 {
                    return Err("the group did not answer".into());
                }
                let mut fd = PollFd {
                    fd: self.from,
                    events: POLLIN,
                    revents: 0,
                };
                if unsafe { poll(&mut fd, 1, left) } <= 0 {
                    continue;
                }
                let mut buffer = [0u8; 65536];
                let n = unsafe { read(self.from, buffer.as_mut_ptr().cast(), buffer.len()) };
                if n == 0 || (n < 0 && !interrupted(n)) {
                    return Err("the group ended".into());
                }
                self.input.extend_from_slice(&buffer[..n.max(0) as usize]);
            }
        }

        /// Ends the group and everything its users run.
        fn end(self) {
            unsafe {
                kill(self.pid, SIGKILL);
                let mut status = 0;
                waitpid(self.pid, &mut status, 0);
            }
            self.forget();
        }

        /// What is left of a group that ended: its pipes, and its servers. The system stops a process whose parent
        /// ends only if that parent may signal it, and a group may not signal its servers once it is gone, so they
        /// are stopped here: by a process that becomes each of the group's users and stops all it runs.
        fn forget(self) {
            unsafe {
                close(self.to);
                close(self.from);
            }
            for user in &self.users {
                let pid = unsafe { fork() };
                if pid == 0 {
                    unsafe {
                        if setgroups(0, std::ptr::null()) == 0 && setgid(user.gid) == 0 && setuid(user.uid) == 0 {
                            kill(-1, SIGKILL);
                        }
                        _exit(0);
                    }
                }
                if pid > 0 {
                    let mut status = 0;
                    unsafe { waitpid(pid, &mut status, 0) };
                }
            }
        }
    }

    fn write_all(fd: i32, mut bytes: &[u8]) -> bool {
        while !bytes.is_empty() {
            let n = unsafe { write(fd, bytes.as_ptr().cast(), bytes.len()) };
            if n < 0 && interrupted(n) {
                continue;
            }
            if n <= 0 {
                return false;
            }
            bytes = &bytes[n as usize..];
        }
        true
    }

    fn end_groups(groups: &mut HashMap<String, Group>) {
        for (_, group) in groups.drain() {
            group.end();
        }
    }

    /// What a group order names.
    struct GroupOrder {
        id: String,
        me: crate::confine::Ids,
        servers: Vec<crate::confine::Ids>,
        add: Vec<std::path::PathBuf>,
        warm: Vec<std::path::PathBuf>,
    }

    fn read_group(order: &Value) -> Result<GroupOrder, String> {
        let id = order["id"]
            .as_str()
            .filter(|id| !id.is_empty() && !id.contains(['\n', '\r']))
            .ok_or("a group needs an id")?;
        let strings = |key: &str| -> Result<Vec<String>, String> {
            match &order[key] {
                Value::Null => Ok(Vec::new()),
                value => value
                    .as_array()
                    .and_then(|list| list.iter().map(|v| v.as_str().map(str::to_string)).collect())
                    .ok_or(format!("{key} must be a list of strings")),
            }
        };
        let me = crate::confine::Ids::parse(order["as"].as_str().ok_or("a group needs as: \"<uid>:<gid>\"")?)?;
        let servers = crate::confine::Ids::parse_list(&strings("servers")?.join(","))?;
        if servers.is_empty() {
            return Err("a group needs servers: the users its servers run as".into());
        }
        let paths = |key: &str| strings(key).map(|list| list.into_iter().map(std::path::PathBuf::from).collect());
        Ok(GroupOrder {
            id: id.to_string(),
            me,
            servers,
            add: paths("add")?,
            warm: paths("warm")?,
        })
    }

    /// Makes the group's parent and waits until it is ready.
    fn make_group(
        order: GroupOrder,
        base: &Base,
        parse: &Parse,
        servers: &HashMap<String, Server>,
        groups: &mut HashMap<String, Group>,
    ) -> Result<i32, String> {
        if unsafe { geteuid() } != 0 {
            return Err("a group needs the parent started as root".into());
        }
        if groups.contains_key(&order.id) || servers.contains_key(&order.id) {
            return Err(format!("{} is running: stop it first", order.id));
        }
        let mut users = order.servers.clone();
        users.push(order.me);
        let held = |ids: &crate::confine::Ids| {
            groups
                .values()
                .flat_map(|g| g.users.iter())
                .any(|u| u.uid == ids.uid || u.gid == ids.gid)
                || servers
                    .values()
                    .any(|s| s.uid == Some(ids.uid) || s.gid == Some(ids.gid))
        };
        if users.iter().any(held) {
            return Err("a user of the group is another group's or a server's".into());
        }
        let (mut orders, mut answers) = ([-1i32; 2], [-1i32; 2]);
        if unsafe { pipe2(orders.as_mut_ptr(), O_CLOEXEC) } != 0
            || unsafe { pipe2(answers.as_mut_ptr(), O_CLOEXEC) } != 0
        {
            let error = std::io::Error::last_os_error();
            unsafe {
                for fd in orders.into_iter().chain(answers) {
                    if fd >= 0 {
                        close(fd);
                    }
                }
            }
            return Err(format!("pipe: {error}"));
        }
        let _ = std::io::stdout().flush();
        let _ = std::io::stderr().flush();
        // Nothing of the other servers or groups reaches the new parent.
        let others: Vec<i32> = [orders[1], answers[0]]
            .into_iter()
            .chain(servers.values().map(|s| s.out).filter(|fd| *fd >= 0))
            .chain(groups.values().flat_map(|g| [g.to, g.from]))
            .collect();
        let parent = unsafe { getpid() };
        let pid = unsafe { fork() };
        if pid < 0 {
            let error = std::io::Error::last_os_error();
            unsafe {
                for fd in orders.into_iter().chain(answers) {
                    close(fd);
                }
            }
            return Err(format!("fork: {error}"));
        }
        if pid == 0 {
            become_group(&order, orders[0], answers[1], &others, parent, base, parse);
        }
        unsafe {
            close(orders[0]);
            close(answers[1]);
        }
        let mut group = Group {
            pid,
            to: orders[1],
            from: answers[0],
            input: Vec::new(),
            users,
        };
        match group.answer(|said| said["ready"] == true, GROUP_READY) {
            Ok(_) => {
                groups.insert(order.id, group);
                Ok(pid)
            }
            Err(error) => {
                group.end();
                Err(format!("the group did not start: {error}"))
            }
        }
    }

    /// The group's parent: it is confined before it reads anything of its own, then extends what it shares and takes
    /// orders. It never returns.
    fn become_group(
        order: &GroupOrder,
        orders: i32,
        answers: i32,
        others: &[i32],
        parent: i32,
        base: &Base,
        parse: &Parse,
    ) -> ! {
        crate::alloc::start_afresh();
        let failed = |what: &str| format!("{what}: {}", std::io::Error::last_os_error());
        let ready = (|| -> Result<(), String> {
            unsafe {
                if dup2(orders, 0) < 0 || dup2(answers, 1) < 0 {
                    return Err(failed("pipes"));
                }
                for fd in others.iter().copied().chain([orders, answers]) {
                    close(fd);
                }
                if prctl(PR_SET_PDEATHSIG, SIGKILL as u64, 0, 0, 0) != 0 {
                    return Err(failed("parent death signal"));
                }
                if getppid() != parent {
                    return Err("the parent ended".into());
                }
            }
            crate::confine::confine(order.me, &order.servers)?;
            // Set again: changing the user clears it.
            unsafe {
                if prctl(PR_SET_PDEATHSIG, SIGKILL as u64, 0, 0, 0) != 0 || getppid() != parent {
                    return Err(failed("parent death signal"));
                }
            }
            base.extend(&order.add, &order.warm)
        })();
        let code = match ready {
            Ok(()) => {
                let confined = Confined {
                    me: order.me,
                    servers: order.servers.clone(),
                };
                match serve_orders(base, parse, Some(&confined)) {
                    Ok(()) => 0,
                    Err(message) => {
                        eprintln!("lyite parent: group {}: {message}", order.id);
                        1
                    }
                }
            }
            Err(message) => {
                eprintln!("lyite parent: group {} not started: {message}", order.id);
                126
            }
        };
        let _ = std::io::stderr().flush();
        unsafe { _exit(code) }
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
        confined: Option<&Confined>,
    ) -> Result<i32, String> {
        if servers.contains_key(&start.id) {
            return Err(format!("{} is running: stop it first", start.id));
        }
        if let Some(c) = confined {
            let named = start
                .uid
                .zip(start.gid)
                .map(|(uid, gid)| crate::confine::Ids { uid, gid });
            if !named.is_some_and(|ids| c.servers.contains(&ids)) {
                return Err("the parent is confined: a server runs as one of --server-users".into());
            }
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
            become_server(
                &start,
                pipe[1],
                &others,
                parent,
                base,
                parse,
                confined.map(|c| c.me.uid),
            );
        }
        unsafe { close(pipe[1]) };
        servers.insert(
            start.id,
            Server {
                pid,
                out: pipe[0],
                line: Vec::new(),
                uid: start.uid,
                gid: start.gid,
            },
        );
        Ok(pid)
    }

    /// The new process: it takes the user and limits of the order, then serves. It never returns.
    fn become_server(
        start: &Start,
        out: i32,
        others: &[i32],
        parent: i32,
        base: &Base,
        parse: &Parse,
        confined: Option<u32>,
    ) -> ! {
        // Before anything is allocated: the pages the parent wrote stay shared.
        crate::alloc::start_afresh();
        let code = match take_identity(start, out, others, parent, confined) {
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

    /// `confined`: the user of a confined parent, whose capabilities the server gives up once it is its own user.
    fn take_identity(
        start: &Start,
        out: i32,
        others: &[i32],
        parent: i32,
        confined: Option<u32>,
    ) -> Result<(), String> {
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
            let change = || -> Result<(), String> {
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
                Ok(())
            };
            // A confined parent holds the right to change user in effect only while it does.
            match confined {
                Some(_) => crate::confine::with_capabilities(change)?,
                None => change()?,
            }
            if root && setuid(0) == 0 {
                return Err("root could be taken back".into());
            }
            if let Some(parent_uid) = confined {
                crate::confine::drop_capabilities()?;
                if setuid(parent_uid) == 0 || setuid(0) == 0 {
                    return Err("the parent's user could be taken back".into());
                }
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
    fn reap(servers: &mut HashMap<String, Server>, groups: &mut HashMap<String, Group>) {
        loop {
            let mut status = 0i32;
            let pid = unsafe { waitpid(-1, &mut status, WNOHANG) };
            if pid <= 0 {
                return;
            }
            if let Some(id) = groups.iter().find(|(_, g)| g.pid == pid).map(|(id, _)| id.clone()) {
                groups.remove(&id).expect("found above").forget();
                say(&json!({"id": id, "exited": exit_code(status)}));
                continue;
            }
            let Some(id) = servers.iter().find(|(_, s)| s.pid == pid).map(|(id, _)| id.clone()) else {
                continue;
            };
            let mut server = servers.remove(&id).expect("found above");
            while server.out >= 0 {
                forward(&id, &mut server);
            }
            say(&json!({"id": id, "exited": exit_code(status)}));
        }
    }

    fn exit_code(status: i32) -> i32 {
        if status & 0x7f == 0 {
            (status >> 8) & 0xff
        } else {
            128 + (status & 0x7f)
        }
    }

    fn stop_all(servers: &mut HashMap<String, Server>, confined: Option<&Confined>) {
        for server in servers.values() {
            stop(server, confined);
        }
        for server in servers.values() {
            let mut status = 0;
            unsafe { waitpid(server.pid, &mut status, 0) };
        }
        servers.clear();
    }
}
