//! A parent that runs code it does not trust as root: `lyite parent --as <uid>:<gid> --server-users <uid>:<gid>,...`.
//!
//! A parent makes its servers by forking and then becoming each server's user, so it needs the right to change user.
//! As root that right is to every user on the machine. A parent that runs a program it does not trust (one added
//! with `--add` and run by `--warm`, so that every server shares what running it made) gives that right up before
//! it loads anything:
//!
//! - it becomes a user of its own (`--as`), keeping only the capabilities to change user and group, and holds them
//!   in effect only while it changes user (so, for one, it cannot claim another user's credentials on a socket);
//! - a seccomp filter lets it change user and group only to the servers' (`--server-users`), never back to root,
//!   gives it no supplementary groups, and refuses new user namespaces, through which the right to change user
//!   would reach any user again;
//! - it keeps no other capability and can gain none (`no_new_privs`).
//!
//! What runs in such a parent can do no more than become one of its servers, and every server is made from it and
//! shares what it ran anyway. A server made from it gives up the capabilities it inherited once it is its own user.

/// A user and group to run as.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Ids {
    pub uid: u32,
    pub gid: u32,
}

impl Ids {
    /// Reads `uid:gid`; neither may be 0.
    pub fn parse(text: &str) -> Result<Ids, String> {
        let (uid, gid) = text.split_once(':').ok_or(format!("{text}: not uid:gid"))?;
        let number = |s: &str| -> Result<u32, String> {
            s.trim()
                .parse::<u32>()
                .ok()
                .filter(|n| *n != 0 && *n != u32::MAX)
                .ok_or(format!("{text}: a uid and a gid are numbers other than 0"))
        };
        Ok(Ids {
            uid: number(uid)?,
            gid: number(gid)?,
        })
    }

    /// Reads `uid:gid,uid:gid,...`.
    /// The most users `--server-users` may name: each is a test in the filter, which the kernel limits.
    pub const MAX_SERVERS: usize = 64;

    pub fn parse_list(text: &str) -> Result<Vec<Ids>, String> {
        let list: Vec<Ids> = text
            .split(',')
            .filter(|s| !s.trim().is_empty())
            .map(Ids::parse)
            .collect::<Result<_, _>>()?;
        if list.is_empty() {
            return Err("--server-users names no user".into());
        }
        if list.len() > Ids::MAX_SERVERS {
            return Err(format!("--server-users names more than {} users", Ids::MAX_SERVERS));
        }
        Ok(list)
    }
}

#[cfg(target_os = "linux")]
pub use linux::{as_user, confine, drop_capabilities, with_capabilities};

#[cfg(target_os = "linux")]
mod linux {
    use super::Ids;

    #[repr(C)]
    struct CapHeader {
        version: u32,
        pid: i32,
    }

    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    struct CapData {
        effective: u32,
        permitted: u32,
        inheritable: u32,
    }

    #[repr(C)]
    struct SockFilter {
        code: u16,
        jt: u8,
        jf: u8,
        k: u32,
    }

    #[repr(C)]
    struct SockFprog {
        len: u16,
        filter: *const SockFilter,
    }

    extern "C" {
        fn prctl(option: i32, a: u64, b: u64, c: u64, d: u64) -> i32;
        fn setgroups(count: usize, groups: *const u32) -> i32;
        fn setresgid(r: u32, e: u32, s: u32) -> i32;
        fn setresuid(r: u32, e: u32, s: u32) -> i32;
        fn geteuid() -> u32;
        fn syscall(number: i64, ...) -> i64;
    }

    const PR_SET_KEEPCAPS: i32 = 8;
    const PR_CAPBSET_DROP: i32 = 24;
    const PR_SET_NO_NEW_PRIVS: i32 = 38;
    const PR_SET_SECCOMP: i32 = 22;
    const PR_CAP_AMBIENT: i32 = 47;
    const PR_CAP_AMBIENT_CLEAR_ALL: u64 = 4;
    const SECCOMP_MODE_FILTER: u64 = 2;
    const CAP_SETGID: u32 = 6;
    const CAP_SETUID: u32 = 7;
    const LINUX_CAPABILITY_VERSION_3: u32 = 0x2008_0522;

    #[cfg(target_arch = "x86_64")]
    mod sys {
        pub const ARCH: u32 = 0xC000_003E;
        pub const CAPGET: i64 = 125;
        pub const CAPSET: i64 = 126;
        pub const SETUID: u32 = 105;
        pub const SETGID: u32 = 106;
        pub const SETREUID: u32 = 113;
        pub const SETREGID: u32 = 114;
        pub const SETGROUPS: u32 = 116;
        pub const SETRESUID: u32 = 117;
        pub const SETRESGID: u32 = 119;
        pub const SETFSUID: u32 = 122;
        pub const SETFSGID: u32 = 123;
        pub const CLONE: u32 = 56;
        pub const UNSHARE: u32 = 272;
        pub const SETNS: u32 = 308;
        pub const CLONE3: u32 = 435;
        /// The x32 calls, which carry this bit and the same architecture: refused, so none of the above is reached
        /// under another number.
        pub const X32: Option<u32> = Some(0x4000_0000);
    }

    #[cfg(target_arch = "aarch64")]
    mod sys {
        pub const ARCH: u32 = 0xC000_00B7;
        pub const CAPGET: i64 = 90;
        pub const CAPSET: i64 = 91;
        pub const SETREGID: u32 = 143;
        pub const SETGID: u32 = 144;
        pub const SETREUID: u32 = 145;
        pub const SETUID: u32 = 146;
        pub const SETRESUID: u32 = 147;
        pub const SETRESGID: u32 = 149;
        pub const SETFSUID: u32 = 151;
        pub const SETFSGID: u32 = 152;
        pub const SETGROUPS: u32 = 159;
        pub const UNSHARE: u32 = 97;
        pub const SETNS: u32 = 268;
        pub const CLONE: u32 = 220;
        pub const CLONE3: u32 = 435;
        pub const X32: Option<u32> = None;
    }

    const CLONE_NEWUSER: u32 = 0x1000_0000;
    const EPERM: u32 = 1;
    const ENOSYS: u32 = 38;
    const RET_ALLOW: u32 = 0x7fff_0000;
    const RET_ERRNO: u32 = 0x0005_0000;
    const RET_KILL_PROCESS: u32 = 0x8000_0000;

    /// Becomes `me`, keeping only the right to become one of `servers`, as the module says. Call it before anything
    /// is loaded, on the process's only thread.
    pub fn confine(me: Ids, servers: &[Ids]) -> Result<(), String> {
        let failed = |what: &str| format!("{what}: {}", std::io::Error::last_os_error());
        if servers.iter().any(|s| s.uid == me.uid || s.gid == me.gid) {
            return Err("--as names a user or group of a server".into());
        }
        unsafe {
            if geteuid() != 0 {
                return Err("--as needs the parent started as root".into());
            }
            // Every capability but the two kept leaves the bounding set while root may still change it.
            for cap in 0..64u64 {
                if cap != u64::from(CAP_SETUID) && cap != u64::from(CAP_SETGID) {
                    let _ = prctl(PR_CAPBSET_DROP, cap, 0, 0, 0);
                }
            }
            if prctl(PR_SET_KEEPCAPS, 1, 0, 0, 0) != 0 {
                return Err(failed("keep capabilities"));
            }
            if setgroups(0, std::ptr::null()) != 0 {
                return Err(failed("groups"));
            }
            if setresgid(me.gid, me.gid, me.gid) != 0 {
                return Err(failed("gid"));
            }
            if setresuid(me.uid, me.uid, me.uid) != 0 {
                return Err(failed("uid"));
            }
            let _ = prctl(PR_SET_KEEPCAPS, 0, 0, 0, 0);
            set_capabilities(0, KEPT)?;
            if prctl(PR_CAP_AMBIENT, PR_CAP_AMBIENT_CLEAR_ALL, 0, 0, 0) != 0 {
                return Err(failed("ambient capabilities"));
            }
            if prctl(PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0) != 0 {
                return Err(failed("no new privileges"));
            }
            let filter = filter(me, servers);
            let program = SockFprog {
                len: u16::try_from(filter.len()).map_err(|_| "too many server users")?,
                filter: filter.as_ptr(),
            };
            if prctl(
                PR_SET_SECCOMP,
                SECCOMP_MODE_FILTER,
                &program as *const SockFprog as u64,
                0,
                0,
            ) != 0
            {
                return Err(failed("seccomp"));
            }
            // What the filter is for, tried with the capabilities in effect: root is out of reach, and so is any user
            // but the servers'.
            with_capabilities(|| {
                if setresuid(0, u32::MAX, u32::MAX) == 0 || setresgid(0, u32::MAX, u32::MAX) == 0 {
                    return Err("root could be taken back".to_string());
                }
                if let Some(stranger) = (1..u32::MAX).find(|n| *n != me.uid && servers.iter().all(|s| s.uid != *n)) {
                    if setresuid(u32::MAX, stranger, u32::MAX) == 0 {
                        return Err("a user other than the servers' could be taken".into());
                    }
                }
                Ok(())
            })?;
        }
        Ok(())
    }

    /// The two capabilities a confined parent keeps: permitted always, in effect only within [`with_capabilities`].
    const KEPT: u32 = (1 << CAP_SETUID) | (1 << CAP_SETGID);

    /// Runs `f` with the capabilities a confined parent keeps in effect, and puts them out of effect again after.
    pub fn with_capabilities<T>(f: impl FnOnce() -> T) -> T {
        if set_capabilities(KEPT, KEPT).is_err() {
            std::process::abort();
        }
        let out = f();
        // A server made in `f` has its own capabilities; this process holds them in effect no longer than it needs.
        if set_capabilities(0, KEPT).is_err() {
            std::process::abort();
        }
        out
    }

    /// Runs `f` with `uid` as the effective user, then takes `me` back: a confined parent signals a server this way,
    /// since a process may signal only its own user's. `uid` is a server's, which the filter lets it take, and `me`
    /// its own.
    pub fn as_user<T>(uid: u32, me: u32, f: impl FnOnce() -> T) -> T {
        with_capabilities(|| unsafe {
            let took = setresuid(u32::MAX, uid, u32::MAX) == 0;
            let out = f();
            if took && setresuid(u32::MAX, me, u32::MAX) != 0 {
                // A parent that cannot be itself again must not go on as a server's user.
                std::process::abort();
            }
            out
        })
    }

    /// Gives up every capability, for a server made by a confined parent once it is its own user.
    pub fn drop_capabilities() -> Result<(), String> {
        unsafe {
            if prctl(PR_CAP_AMBIENT, PR_CAP_AMBIENT_CLEAR_ALL, 0, 0, 0) != 0 {
                return Err(format!("ambient capabilities: {}", std::io::Error::last_os_error()));
            }
        }
        set_capabilities(0, 0)?;
        let mut header = CapHeader {
            version: LINUX_CAPABILITY_VERSION_3,
            pid: 0,
        };
        let mut data = [CapData::default(); 2];
        if unsafe { syscall(sys::CAPGET, &mut header as *mut CapHeader, data.as_mut_ptr()) } != 0 {
            return Err(format!("capabilities: {}", std::io::Error::last_os_error()));
        }
        if data.iter().any(|d| d.effective | d.permitted | d.inheritable != 0) {
            return Err("a capability is left".into());
        }
        Ok(())
    }

    fn set_capabilities(effective: u32, permitted: u32) -> Result<(), String> {
        let mut header = CapHeader {
            version: LINUX_CAPABILITY_VERSION_3,
            pid: 0,
        };
        let data = [
            CapData {
                effective,
                permitted,
                inheritable: 0,
            },
            CapData::default(),
        ];
        if unsafe { syscall(sys::CAPSET, &mut header as *mut CapHeader, data.as_ptr()) } != 0 {
            return Err(format!("capabilities: {}", std::io::Error::last_os_error()));
        }
        Ok(())
    }

    /// A seccomp program, written with labels and assembled to the jumps the kernel reads.
    enum Op {
        LoadNr,
        LoadArch,
        /// The low 32 bits of argument `n`: user and group ids are 32-bit, and the kernel reads no more of them.
        LoadArg(u32),
        /// Jump to the label when the loaded value equals `k`, else go on.
        IfEq(u32, usize),
        /// Jump to the label when the loaded value is at least `k`.
        IfGe(u32, usize),
        /// Jump to the label when the loaded value has a bit of `k`.
        IfAny(u32, usize),
        Ret(u32),
        Label(usize),
    }

    fn filter(me: Ids, servers: &[Ids]) -> Vec<SockFilter> {
        let uids: Vec<u32> = servers.iter().map(|s| s.uid).collect();
        // The parent's own uid too, for the calls that change only the effective user ([`as_user`]): it gives a
        // server's user back.
        let back: Vec<u32> = uids.iter().copied().chain([me.uid]).collect();
        let gids: Vec<u32> = servers.iter().map(|s| s.gid).collect();
        let mut labels = 0;
        let mut label = || {
            labels += 1;
            labels
        };
        let (deny, allow, kill) = (label(), label(), label());
        let native = label();
        let mut ops = vec![
            Op::LoadArch,
            Op::IfEq(sys::ARCH, native),
            Op::Ret(RET_KILL_PROCESS),
            Op::Label(native),
            Op::LoadNr,
        ];
        if let Some(x32) = sys::X32 {
            ops.push(Op::IfGe(x32, kill));
        }
        // Each call that changes user or group: the label of its check.
        let checks: Vec<(u32, usize)> = [
            sys::SETUID,
            sys::SETGID,
            sys::SETFSUID,
            sys::SETFSGID,
            sys::SETREUID,
            sys::SETREGID,
            sys::SETRESUID,
            sys::SETRESGID,
            sys::SETGROUPS,
            sys::CLONE,
        ]
        .into_iter()
        .map(|nr| (nr, label()))
        .collect();
        for (nr, at) in &checks {
            ops.push(Op::IfEq(*nr, *at));
        }
        ops.push(Op::IfEq(sys::UNSHARE, deny));
        ops.push(Op::IfEq(sys::SETNS, deny));
        let nosys = label();
        ops.push(Op::IfEq(sys::CLONE3, nosys));
        ops.push(Op::Ret(RET_ALLOW));
        // Argument `n` must be one of `ids`, or -1 (left as it is) where `keep` is true; the checks of a call run one
        // argument after another and end in allow.
        let mut args = |ops: &mut Vec<Op>, at: usize, count: u32, ids: &[u32], keep: bool| {
            ops.push(Op::Label(at));
            for n in 0..count {
                let ok = label();
                ops.push(Op::LoadArg(n));
                for id in ids {
                    ops.push(Op::IfEq(*id, ok));
                }
                if keep {
                    ops.push(Op::IfEq(u32::MAX, ok));
                }
                ops.push(Op::Ret(RET_ERRNO | EPERM));
                ops.push(Op::Label(ok));
            }
            ops.push(Op::Ret(RET_ALLOW));
        };
        for (nr, at) in &checks {
            match *nr {
                n if n == sys::SETUID || n == sys::SETFSUID => args(&mut ops, *at, 1, &uids, false),
                n if n == sys::SETGID || n == sys::SETFSGID => args(&mut ops, *at, 1, &gids, false),
                n if n == sys::SETREUID => args(&mut ops, *at, 2, &back, true),
                n if n == sys::SETREGID => args(&mut ops, *at, 2, &gids, true),
                n if n == sys::SETRESUID => args(&mut ops, *at, 3, &back, true),
                n if n == sys::SETRESGID => args(&mut ops, *at, 3, &gids, true),
                n if n == sys::SETGROUPS => {
                    // Only to no supplementary group at all.
                    ops.push(Op::Label(*at));
                    ops.push(Op::LoadArg(0));
                    ops.push(Op::IfEq(0, allow));
                    ops.push(Op::Ret(RET_ERRNO | EPERM));
                }
                _ => {
                    // clone: any flags but a new user namespace.
                    ops.push(Op::Label(*at));
                    ops.push(Op::LoadArg(0));
                    ops.push(Op::IfAny(CLONE_NEWUSER, deny));
                    ops.push(Op::Ret(RET_ALLOW));
                }
            }
        }
        ops.push(Op::Label(deny));
        ops.push(Op::Ret(RET_ERRNO | EPERM));
        ops.push(Op::Label(nosys));
        ops.push(Op::Ret(RET_ERRNO | ENOSYS));
        ops.push(Op::Label(allow));
        ops.push(Op::Ret(RET_ALLOW));
        ops.push(Op::Label(kill));
        ops.push(Op::Ret(RET_KILL_PROCESS));
        assemble(&ops)
    }

    fn assemble(ops: &[Op]) -> Vec<SockFilter> {
        const LD_W_ABS: u16 = 0x20;
        const JEQ_K: u16 = 0x15;
        const JGE_K: u16 = 0x35;
        const JSET_K: u16 = 0x45;
        const RET_K: u16 = 0x06;
        const JA: u16 = 0x05;
        // Where each label is, counted in instructions.
        let mut at = std::collections::HashMap::new();
        let mut n = 0usize;
        for op in ops {
            match op {
                Op::Label(l) => {
                    at.insert(*l, n);
                }
                Op::IfEq(..) | Op::IfGe(..) | Op::IfAny(..) => n += 2,
                _ => n += 1,
            }
        }
        let mut out = Vec::with_capacity(n);
        let ins = |code, jt, jf, k| SockFilter { code, jt, jf, k };
        for op in ops {
            // A test jumps only forward and at most 255 instructions, so each is a test that skips one instruction
            // when it fails, then an unconditional jump, which reaches any label after it.
            let mut branch = |test: u16, k: u32, l: &usize| {
                out.push(ins(test, 0, 1, k));
                let here = out.len();
                out.push(ins(JA, 0, 0, (at[l] - here - 1) as u32));
            };
            match op {
                Op::Label(_) => {}
                Op::LoadNr => out.push(ins(LD_W_ABS, 0, 0, 0)),
                Op::LoadArch => out.push(ins(LD_W_ABS, 0, 0, 4)),
                // seccomp_data.args[n] starts at 16 + 8n; its low half comes first on these little-endian machines.
                Op::LoadArg(a) => out.push(ins(LD_W_ABS, 0, 0, 16 + 8 * a)),
                Op::IfEq(k, l) => branch(JEQ_K, *k, l),
                Op::IfGe(k, l) => branch(JGE_K, *k, l),
                Op::IfAny(k, l) => branch(JSET_K, *k, l),
                Op::Ret(k) => out.push(ins(RET_K, 0, 0, *k)),
            }
        }
        out
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::Ids;

    extern "C" {
        fn fork() -> i32;
        fn waitpid(pid: i32, status: *mut i32, options: i32) -> i32;
        fn geteuid() -> u32;
        fn setresuid(r: u32, e: u32, s: u32) -> i32;
        fn setresgid(r: u32, e: u32, s: u32) -> i32;
        fn setgroups(count: usize, groups: *const u32) -> i32;
        fn unshare(flags: i32) -> i32;
        fn _exit(code: i32) -> !;
    }

    /// Runs `check` in a process of its own and answers what it returned: the confinement cannot be undone, so the
    /// test process itself is never confined.
    fn in_child(check: fn() -> i32) -> i32 {
        unsafe {
            let pid = fork();
            if pid == 0 {
                _exit(check());
            }
            let mut status = 0;
            waitpid(pid, &mut status, 0);
            if status & 0x7f == 0 {
                (status >> 8) & 0xff
            } else {
                100 + (status & 0x7f)
            }
        }
    }

    #[test]
    fn a_confined_process_becomes_its_servers_users_and_no_one_else() {
        if unsafe { geteuid() } != 0 {
            eprintln!("skipped: confinement needs root");
            return;
        }
        let code = in_child(|| {
            let me = Ids { uid: 31400, gid: 31400 };
            let server = Ids { uid: 31501, gid: 31502 };
            if super::confine(me, &[server]).is_err() {
                return 1;
            }
            // Out of effect between changes of user: not even a server's group can be taken.
            if unsafe { setresgid(u32::MAX, 31502, u32::MAX) } == 0 {
                return 8;
            }
            super::with_capabilities(|| unsafe {
                if setresuid(0, 0, 0) == 0 || setresuid(u32::MAX, 0, u32::MAX) == 0 {
                    return 2;
                }
                if setresuid(u32::MAX, 31502, u32::MAX) == 0 || setresgid(u32::MAX, 31501, u32::MAX) == 0 {
                    return 3;
                }
                if setgroups(1, &31502) == 0 {
                    return 4;
                }
                const CLONE_NEWUSER: i32 = 0x1000_0000;
                if unshare(CLONE_NEWUSER) == 0 {
                    return 5;
                }
                // A server's user and group are allowed.
                if setresgid(u32::MAX, 31502, u32::MAX) != 0 {
                    return 6;
                }
                0
            })
            .max(unsafe {
                // And the effective user can be given back.
                if !super::as_user(31501, 31400, || geteuid() == 31501) || geteuid() != 31400 {
                    7
                } else {
                    0
                }
            })
        });
        assert_eq!(code, 0, "check {code} failed");
    }

    #[test]
    fn a_server_of_a_confined_process_keeps_no_capability() {
        if unsafe { geteuid() } != 0 {
            eprintln!("skipped: confinement needs root");
            return;
        }
        let code = in_child(|| {
            if super::confine(Ids { uid: 31400, gid: 31400 }, &[Ids { uid: 31501, gid: 31501 }]).is_err() {
                return 1;
            }
            let became = super::with_capabilities(|| unsafe {
                setresgid(31501, 31501, 31501) == 0 && setresuid(31501, 31501, 31501) == 0
            });
            if !became {
                return 2;
            }
            if super::drop_capabilities().is_err() {
                return 3;
            }
            unsafe {
                if setresuid(31400, 31400, 31400) == 0 || setresuid(0, 0, 0) == 0 {
                    return 4;
                }
            }
            0
        });
        assert_eq!(code, 0, "check {code} failed");
    }

    #[test]
    fn users_are_read_as_uid_gid_pairs_other_than_root() {
        assert_eq!(Ids::parse("5:6"), Ok(Ids { uid: 5, gid: 6 }));
        assert!(Ids::parse("0:6").is_err());
        assert!(Ids::parse("5").is_err());
        assert_eq!(Ids::parse_list("5:5,7:7").unwrap().len(), 2);
        let many = (1..=65).map(|n| format!("{n}:{n}")).collect::<Vec<_>>().join(",");
        assert!(Ids::parse_list(&many).is_err());
    }
}
