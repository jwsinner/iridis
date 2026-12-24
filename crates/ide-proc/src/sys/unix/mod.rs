//! Unix (Linux, macOS): process groups and sessions, signals, nice/darwin background.

mod list;
mod pty;
mod reaper;

use std::io;
use std::os::unix::ffi::OsStrExt as _;
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::process::{Child, ChildStderr, ChildStdin, ChildStdout};
use std::time::Duration;

use super::Member;
use crate::record::ExitInfo;
use crate::spec::{CommandSpec, std_stdio};
use crate::{Priority, PtySize};

pub(crate) use pty::{PtyMaster, PtyRead, PtyWrite};
pub(crate) use reaper::active as crash_cleanup_active;

/// Short names of every live process on the machine (a process-table scan).
pub(crate) fn process_names() -> io::Result<Vec<String>> {
    let mut out = Vec::new();
    list::scan(|p| out.push(String::from_utf8_lossy(p.name.as_bytes()).into_owned()))?;
    Ok(out)
}

/// The root process of an owned tree.
pub(crate) struct Leader {
    child: Child,
}

impl Leader {
    pub(crate) fn pid(&self) -> u32 {
        self.child.id()
    }

    pub(crate) fn try_wait(&mut self) -> io::Result<Option<ExitInfo>> {
        Ok(self.child.try_wait()?.map(exit_info))
    }

    pub(crate) fn wait(&mut self) -> io::Result<ExitInfo> {
        self.child.wait().map(exit_info)
    }
}

fn exit_info(status: std::process::ExitStatus) -> ExitInfo {
    match (status.code(), status.signal()) {
        (Some(c), _) => ExitInfo::Code(c),
        (None, Some(s)) => ExitInfo::Signal(s),
        (None, None) => ExitInfo::Code(-1),
    }
}

/// An owned tree: every live process whose process group or session ID equals the root's
/// PID, plus every descendant that left both with `setsid` (`list.rs`; ADR 0210).
///
/// Invariants: the kernel does not reuse a PID while a process group or session with that ID
/// still has members, so `leader` keeps naming this tree even after the root is reaped.
/// `tracked` holds every escaped member seen by a `refresh`, as `(pid, start time)` sorted by
/// PID, so it stays owned after its parent exits and it is re-parented; on Linux `pidfds`
/// (same order) holds a pidfd for each, so signals cannot reach a reused PID.
pub(crate) struct Tree {
    leader: u32,
    pty: bool,
    tracked: Vec<(u32, u64)>,
    #[cfg(any(target_os = "linux", target_os = "android"))]
    pidfds: Vec<Option<std::os::fd::OwnedFd>>,
    /// The graceful request has gone to the escaped members (see `Member::escaped`).
    escaped_asked: bool,
}

impl Tree {
    fn new(leader: u32, pty: bool) -> Self {
        reaper::register(leader);
        Self {
            leader,
            pty,
            tracked: Vec::new(),
            #[cfg(any(target_os = "linux", target_os = "android"))]
            pidfds: Vec::new(),
            escaped_asked: false,
        }
    }

    /// Live members (primary, escaped and tracked). Does not change what is tracked.
    pub(crate) fn members(&self) -> io::Result<Vec<Member>> {
        list::members(self.leader, &self.tracked)
    }

    /// Live members, and remembers every escaped member so it stays owned once its parent
    /// exits (tells the crash reaper too). Forgets tracked processes that have exited.
    pub(crate) fn refresh(&mut self) -> io::Result<Vec<Member>> {
        let members = self.members()?;
        let live = |pid: u32, start: u64| {
            members
                .iter()
                .any(|m| m.pid == pid && m.start == start && m.escaped)
        };
        if self.tracked.iter().any(|&(pid, start)| !live(pid, start)) {
            let mut i = 0;
            while i < self.tracked.len() {
                let (pid, start) = self.tracked[i];
                if live(pid, start) {
                    i += 1;
                } else {
                    self.tracked.remove(i);
                    #[cfg(any(target_os = "linux", target_os = "android"))]
                    self.pidfds.remove(i);
                }
            }
        }
        for m in members.iter().filter(|m| m.escaped && !m.never_owned) {
            if let Err(at) = self.tracked.binary_search(&(m.pid, m.start)) {
                // A stale entry with the same PID was removed above, so `at` is the slot.
                self.tracked.insert(at, (m.pid, m.start));
                #[cfg(any(target_os = "linux", target_os = "android"))]
                self.pidfds.insert(at, pidfd::open(m.pid, m.start));
                reaper::track(self.leader, m.pid, m.start);
            }
        }
        Ok(members)
    }

    /// True while escaped members are left that have not had the graceful request, and no
    /// primary member remains: the caller should ask them now.
    pub(crate) fn escaped_pending(&self, members: &[Member]) -> bool {
        !self.escaped_asked
            && !members.iter().any(|m| m.owned() && !m.escaped)
            && members.iter().any(|m| m.owned() && m.escaped)
    }

    /// Asks the tree to exit: the primary members if any is left, else the escaped ones.
    /// Returns true if at least one signal was delivered (or there was nothing left to
    /// signal).
    pub(crate) fn graceful(&mut self, members: &[Member]) -> bool {
        if members.iter().all(|m| m.never_owned) {
            return true;
        }
        let which = self.graceful_targets(members);
        let mut sent = false;
        if self.pty {
            // Terminal hang-up: what closing a terminal window does. Interactive shells
            // ignore SIGTERM but exit (and hang up their jobs) on SIGHUP.
            sent |= self.signal(members, which, libc::SIGHUP);
        }
        sent |= self.signal(members, which, libc::SIGTERM);
        // Stopped processes (Ctrl+Z) cannot act on SIGTERM until continued.
        self.signal(members, which, libc::SIGCONT);
        sent
    }

    /// Repeats SIGTERM (see `StopOptions::resend`), to the same targets as `graceful`.
    pub(crate) fn resend_graceful(&mut self, members: &[Member]) {
        let which = self.graceful_targets(members);
        self.signal(members, which, libc::SIGTERM);
        self.signal(members, which, libc::SIGCONT);
    }

    /// Escaped members get the graceful request only once the primary ones are gone: they
    /// are a VM's port programs, which the VM shuts down in its own order, and its
    /// `erl_child_setup`, whose death under a running VM makes the VM abort and write
    /// `erl_crash.dump` (ADR 0210).
    fn graceful_targets(&mut self, members: &[Member]) -> Which {
        if members.iter().any(|m| m.owned() && !m.escaped) {
            Which::Primary
        } else {
            self.escaped_asked = true;
            Which::Escaped
        }
    }

    /// SIGKILL to the tree, primary members first, so a VM is already dying when its
    /// `erl_child_setup` goes (no crash dump). `_settle` is unused: a killed process is a
    /// zombie (filtered from listings) as soon as the signal is delivered.
    pub(crate) fn force(&mut self, members: &[Member], _settle: Duration) -> io::Result<()> {
        self.signal(members, Which::Primary, libc::SIGKILL);
        self.signal(members, Which::Escaped, libc::SIGKILL);
        Ok(())
    }

    /// SIGINT to the root's process group (pipe-mode Ctrl+C).
    pub(crate) fn interrupt(&self) -> io::Result<()> {
        // SAFETY: plain syscall; a stale group ID fails with ESRCH.
        if unsafe { libc::killpg(self.leader as libc::pid_t, libc::SIGINT) } == -1 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }

    pub(crate) fn release(&mut self, _never_owned_remaining: bool) {}

    /// The job record was finished: the crash reaper no longer needs to cover this tree.
    pub(crate) fn finished(&mut self) {
        reaper::unregister(self.leader);
    }

    pub(crate) fn raw_priority(&self) -> io::Result<RawPriority> {
        get_raw_priority(self.leader)
    }

    /// Processes a priority change applies to: every owned member, escaped ones included.
    pub(crate) fn priority_targets(&mut self) -> io::Result<Vec<Member>> {
        self.refresh()
    }

    pub(crate) fn set_raw_priority(&self, members: &[Member], p: RawPriority) -> io::Result<()> {
        let mut first_err = None;
        for m in members.iter().filter(|m| !m.never_owned) {
            if let Err(e) = set_raw_priority(m.pid, p) {
                // ESRCH: the process exited meanwhile; not an error for a tree operation.
                if e.raw_os_error() != Some(libc::ESRCH) && first_err.is_none() {
                    first_err = Some(e);
                }
            }
        }
        first_err.map_or(Ok(()), Err)
    }

    /// Sends `sig` to the primary or the escaped owned members.
    ///
    /// Whole process groups are signalled with `killpg` (atomic with respect to forks inside
    /// the group) when the group is known to be this tree's: it holds a primary member, or
    /// (Linux) it is led by a tracked process the pidfd signal just reached. A group that
    /// also holds a never-owned process is signalled process by process so that process is
    /// spared. Other escaped members are signalled one by one: through their pidfd when
    /// tracked (Linux), else by PID right after the listing that found them.
    fn signal(&self, members: &[Member], which: Which, sig: libc::c_int) -> bool {
        let wanted = |m: &Member| m.owned() && m.escaped == (which == Which::Escaped);
        let mut groups: Vec<u32> = Vec::new();
        let mut sent = false;
        for m in members.iter().filter(|m| wanted(m)) {
            if which == Which::Primary {
                groups.push(m.group);
                continue;
            }
            match self.pidfd_signal(m, sig) {
                Some(true) => {
                    sent = true;
                    if m.group == m.pid {
                        groups.push(m.group);
                    }
                }
                Some(false) => {} // exited
                // SAFETY: plain syscall.
                None => sent |= unsafe { libc::kill(m.pid as libc::pid_t, sig) } == 0,
            }
        }
        groups.sort_unstable();
        groups.dedup();
        for g in groups {
            if members.iter().any(|m| m.group == g && m.never_owned) {
                for m in members.iter().filter(|m| m.group == g && wanted(m)) {
                    if which == Which::Primary {
                        // SAFETY: plain syscall.
                        sent |= unsafe { libc::kill(m.pid as libc::pid_t, sig) } == 0;
                    }
                }
            } else {
                // SAFETY: plain syscall.
                sent |= unsafe { libc::killpg(g as libc::pid_t, sig) } == 0;
            }
        }
        sent
    }

    /// Signals a tracked member through its pidfd: `Some(delivered)`, or `None` if there is
    /// no pidfd for it (not tracked, not Linux, or pidfds unavailable).
    #[cfg(any(target_os = "linux", target_os = "android"))]
    fn pidfd_signal(&self, m: &Member, sig: libc::c_int) -> Option<bool> {
        let at = self.tracked.binary_search(&(m.pid, m.start)).ok()?;
        let fd = self.pidfds[at].as_ref()?;
        pidfd::send_signal(fd, sig)
    }

    #[cfg(not(any(target_os = "linux", target_os = "android")))]
    fn pidfd_signal(&self, _m: &Member, _sig: libc::c_int) -> Option<bool> {
        None
    }
}

/// Which owned members a signal goes to.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Which {
    /// In the root's group or session.
    Primary,
    /// Outside them (`Member::escaped`).
    Escaped,
}

/// pidfds (Linux 5.3+): a process handle that cannot come to name another process.
#[cfg(any(target_os = "linux", target_os = "android"))]
pub(crate) mod pidfd {
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};

    /// A pidfd for `pid`, checked to be the process that started at `start` (the PID may
    /// have been reused between the listing and this call). `None` if pidfds are
    /// unavailable or the process is gone.
    pub(crate) fn open(pid: u32, start: u64) -> Option<OwnedFd> {
        let fd = open_raw(pid)?;
        // The pidfd pins whichever process has the PID now; make sure it is the one listed.
        let same = super::list::start_time(pid) == Some(start);
        same.then_some(fd)
    }

    /// `pidfd_open(pid, 0)`, close-on-exec.
    pub(crate) fn open_raw(pid: u32) -> Option<OwnedFd> {
        // SAFETY: plain syscall; returns a new descriptor or -1.
        let fd = unsafe { libc::syscall(libc::SYS_pidfd_open, pid as libc::pid_t, 0) };
        if fd < 0 {
            return None;
        }
        // SAFETY: `fd` is a new descriptor we own.
        Some(unsafe { OwnedFd::from_raw_fd(fd as i32) })
    }

    /// `Some(true)` if delivered, `Some(false)` if the process has exited, `None` if the
    /// call is unsupported.
    pub(crate) fn send_signal(fd: &OwnedFd, sig: libc::c_int) -> Option<bool> {
        // SAFETY: plain syscall on a pidfd we own.
        let rc = unsafe {
            libc::syscall(
                libc::SYS_pidfd_send_signal,
                fd.as_raw_fd(),
                sig,
                std::ptr::null::<libc::siginfo_t>(),
                0,
            )
        };
        if rc == 0 {
            return Some(true);
        }
        match std::io::Error::last_os_error().raw_os_error() {
            Some(libc::ESRCH) => Some(false),
            _ => None,
        }
    }
}

/// Platform priority value: nice value on Linux; Darwin background flag on macOS.
pub(crate) type RawPriority = i32;

/// The platform value for a requested priority.
#[cfg(target_os = "macos")]
pub(crate) fn raw_for(p: Priority) -> RawPriority {
    // Darwin background state lowers CPU and I/O priority and, unlike `nice`, can be
    // cleared again by an unprivileged process.
    match p {
        Priority::Normal => 0,
        Priority::Low | Priority::Idle => libc::PRIO_DARWIN_BG,
    }
}

/// Classifies a platform value.
#[cfg(target_os = "macos")]
pub(crate) fn classify(raw: RawPriority) -> Priority {
    if raw != 0 {
        Priority::Low
    } else {
        Priority::Normal
    }
}

#[cfg(target_os = "macos")]
const WHICH: libc::c_int = libc::PRIO_DARWIN_PROCESS;

/// The platform value for a requested priority.
#[cfg(not(target_os = "macos"))]
pub(crate) fn raw_for(p: Priority) -> RawPriority {
    match p {
        Priority::Normal => 0,
        Priority::Low => 10,
        Priority::Idle => 19,
    }
}

/// Classifies a platform value.
#[cfg(not(target_os = "macos"))]
pub(crate) fn classify(raw: RawPriority) -> Priority {
    match raw {
        ..=0 => Priority::Normal,
        1..=18 => Priority::Low,
        _ => Priority::Idle,
    }
}

#[cfg(not(target_os = "macos"))]
const WHICH: libc::c_int = libc::PRIO_PROCESS as libc::c_int;

/// Sets every thread of process `pid`. Linux nice is a per-thread attribute (NPTL; see
/// setpriority(2), "BUGS"): `setpriority(PRIO_PROCESS, pid)` changes only the thread whose
/// TID is `pid`, and threads inherit nice from the thread that creates them. A BEAM's
/// scheduler threads already exist when Expert is lowered, so each thread is set through
/// `/proc/<pid>/task` (ADR 0171). A thread created during the walk by a thread not yet set
/// keeps the old value.
#[cfg(target_os = "linux")]
fn set_raw_priority(pid: u32, value: RawPriority) -> io::Result<()> {
    use std::fmt::Write as _;
    set_thread_priority(pid, value)?;
    let mut path = String::with_capacity(24);
    let _ = write!(path, "/proc/{pid}/task");
    let Ok(dir) = std::fs::read_dir(&path) else {
        return Ok(());
    };
    for entry in dir.flatten() {
        let Some(tid) = entry
            .file_name()
            .to_str()
            .and_then(|s| s.parse::<u32>().ok())
        else {
            continue;
        };
        if tid == pid {
            continue;
        }
        match set_thread_priority(tid, value) {
            Err(e) if e.raw_os_error() == Some(libc::ESRCH) => {}
            r => r?,
        }
    }
    Ok(())
}

/// Elsewhere one call: on macOS the Darwin background state applies to the whole process.
#[cfg(not(target_os = "linux"))]
fn set_raw_priority(pid: u32, value: RawPriority) -> io::Result<()> {
    set_thread_priority(pid, value)
}

/// One `setpriority` call: on Linux it sets the thread `id`, on macOS the process `id`.
fn set_thread_priority(pid: u32, value: RawPriority) -> io::Result<()> {
    // SAFETY: plain syscall.
    if unsafe { libc::setpriority(WHICH as _, pid as libc::id_t, value) } == -1 {
        let e = io::Error::last_os_error();
        if matches!(e.raw_os_error(), Some(libc::EACCES) | Some(libc::EPERM)) {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "the OS refused the priority change: raising priority (lowering nice) needs \
                 CAP_SYS_NICE or a higher RLIMIT_NICE; the process keeps its current priority",
            ));
        }
        return Err(e);
    }
    Ok(())
}

/// Whether this process may undo a priority lowering (see `crate::priority_restorable`).
/// macOS: the Darwin background state is cleared by the same unprivileged user that set it.
#[cfg(target_os = "macos")]
pub(crate) fn priority_restorable() -> bool {
    true
}

/// Whether this process may undo a priority lowering (see `crate::priority_restorable`).
///
/// Linux lets an unprivileged process lower a nice value only down to `20 - RLIMIT_NICE`
/// (kernel `can_nice`); `CAP_SYS_NICE` lifts the limit. A tree started by this process
/// inherits this process's nice value, so a restore needs that value to be reachable.
#[cfg(not(target_os = "macos"))]
pub(crate) fn priority_restorable() -> bool {
    let own = get_raw_priority(0).unwrap_or(0);
    let mut lim = libc::rlimit {
        rlim_cur: 0,
        rlim_max: 0,
    };
    // SAFETY: plain syscall with a valid out-pointer.
    let ok = unsafe { libc::getrlimit(libc::RLIMIT_NICE, &mut lim) } == 0;
    let lowest = if ok {
        20 - lim.rlim_cur.min(40) as i32
    } else {
        20
    };
    lowest <= own || has_cap_sys_nice()
}

/// `CAP_SYS_NICE` (capability 23) in this process's effective set, from `/proc/self/status`.
#[cfg(not(target_os = "macos"))]
fn has_cap_sys_nice() -> bool {
    const CAP_SYS_NICE: u32 = 23;
    let Ok(status) = std::fs::read_to_string("/proc/self/status") else {
        return false;
    };
    status
        .lines()
        .find_map(|l| l.strip_prefix("CapEff:"))
        .and_then(|v| u64::from_str_radix(v.trim(), 16).ok())
        .is_some_and(|caps| caps & (1 << CAP_SYS_NICE) != 0)
}

/// Darwin background state of `pid` as set by another process (`setpriority` from the IDE
/// sets the *external* flag), read from `proc_pidinfo(PROC_PIDTBSDINFO)`.
///
/// Not `getpriority(PRIO_DARWIN_PROCESS, pid)`: XNU's `get_background_proc`
/// (bsd/kern/kern_resource.c, unchanged from xnu-7195 to xnu-11215 / macOS 15) reads the
/// policy of `current_task()`, the caller, instead of the target, so for any other process
/// it reports the IDE's own state. `proc_pidinfo` fills `pbi_flags` from the target task
/// (`proc_get_darwinbgstate`).
#[cfg(target_os = "macos")]
fn get_raw_priority(pid: u32) -> io::Result<RawPriority> {
    use std::mem::{MaybeUninit, size_of};
    /// `PROC_FLAG_EXT_DARWINBG` from XNU's `sys/proc_info_private.h` (not in libc).
    const PROC_FLAG_EXT_DARWINBG: u32 = 0x10000;
    let mut info = MaybeUninit::<libc::proc_bsdinfo>::zeroed();
    let size = size_of::<libc::proc_bsdinfo>() as libc::c_int;
    // SAFETY: `info` is a properly sized, writable proc_bsdinfo.
    let got = unsafe {
        libc::proc_pidinfo(
            pid as libc::c_int,
            libc::PROC_PIDTBSDINFO,
            0,
            info.as_mut_ptr().cast(),
            size,
        )
    };
    if got != size {
        let e = io::Error::last_os_error();
        return Err(if e.raw_os_error().is_some_and(|c| c != 0) {
            e
        } else {
            io::Error::from_raw_os_error(libc::ESRCH)
        });
    }
    // SAFETY: fully written by proc_pidinfo (checked size above).
    let flags = unsafe { info.assume_init() }.pbi_flags;
    Ok(if flags & PROC_FLAG_EXT_DARWINBG != 0 {
        libc::PRIO_DARWIN_BG
    } else {
        0
    })
}

#[cfg(not(target_os = "macos"))]
fn get_raw_priority(pid: u32) -> io::Result<RawPriority> {
    // SAFETY: errno cleared first because -1 is a valid return value.
    unsafe {
        *errno() = 0;
        let v = libc::getpriority(WHICH as _, pid as libc::id_t);
        if v == -1 && *errno() != 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(v)
    }
}

/// The calling thread's `errno`.
#[cfg(not(target_os = "macos"))]
unsafe fn errno() -> *mut libc::c_int {
    // SAFETY: these functions only return the thread-local errno address.
    unsafe {
        #[cfg(target_os = "linux")]
        return libc::__errno_location();
        #[cfg(target_os = "android")]
        return libc::__errno();
    }
}

/// Spawned pipe-mode process and its standard streams.
pub(crate) struct Spawned {
    pub(crate) leader: Leader,
    pub(crate) tree: Tree,
    pub(crate) stdin: Option<ChildStdin>,
    pub(crate) stdout: Option<ChildStdout>,
    pub(crate) stderr: Option<ChildStderr>,
}

pub(crate) fn spawn_pipes(spec: &CommandSpec) -> io::Result<Spawned> {
    let mut cmd = spec.to_std();
    cmd.stdin(std_stdio(spec.stdin))
        .stdout(std_stdio(spec.stdout))
        .stderr(std_stdio(spec.stderr));
    // New process group, same session. Unlike `setsid` in `pre_exec`, this keeps std on
    // the posix_spawn fast path (no fork of a large IDE address space).
    cmd.process_group(0);
    let mut child = cmd.spawn()?;
    let pid = child.id();
    Ok(Spawned {
        stdin: child.stdin.take(),
        stdout: child.stdout.take(),
        stderr: child.stderr.take(),
        leader: Leader { child },
        tree: Tree::new(pid, false),
    })
}

pub(crate) fn spawn_pty(
    spec: &CommandSpec,
    size: PtySize,
) -> io::Result<(Leader, Tree, PtyMaster)> {
    let (master, slave) = pty::open(size)?;
    let mut cmd = spec.to_std();
    cmd.stdin(slave.try_clone()?)
        .stdout(slave.try_clone()?)
        .stderr(slave);
    // SAFETY: the closure only calls async-signal-safe functions (signal, sigprocmask,
    // setsid, ioctl).
    unsafe {
        cmd.pre_exec(|| {
            reset_signals();
            // New session (and process group) led by the child, with the PTY as its
            // controlling terminal, so job control and Ctrl+C behave as in a terminal.
            if libc::setsid() == -1 {
                return Err(io::Error::last_os_error());
            }
            if libc::ioctl(0, libc::TIOCSCTTY as _, 0) == -1 {
                return Err(io::Error::last_os_error());
            }
            Ok(())
        });
    }
    let child = cmd.spawn()?;
    // Dropping `cmd` closes our copies of the slave, so reads see EOF/EIO once the
    // session's last process closes the terminal.
    drop(cmd);
    let pid = child.id();
    Ok((Leader { child }, Tree::new(pid, true), master))
}

/// Gives a PTY child the signal state a terminal emulator gives its shell: every
/// disposition at its default and nothing blocked. Handlers reset on exec by themselves,
/// but an *ignored* signal stays ignored across exec: an IDE started with SIGINT ignored
/// (`nohup`, a `cmd &` from a non-interactive script, some launchers) would otherwise hand
/// SIG_IGN to the shell and its jobs, and Ctrl+C in the terminal would do nothing. std
/// already resets SIGPIPE and the mask; this covers the rest. Runs in the forked child
/// before exec, so it may only call async-signal-safe functions.
///
/// # Safety
/// Only call between fork and exec.
unsafe fn reset_signals() {
    // SAFETY: signal, sigemptyset and sigprocmask are async-signal-safe; SIGKILL and SIGSTOP
    // are skipped (they cannot be changed) and errors for numbers the OS does not use are
    // ignored.
    unsafe {
        for sig in 1..32 {
            if sig != libc::SIGKILL && sig != libc::SIGSTOP {
                libc::signal(sig, libc::SIG_DFL);
            }
        }
        let mut empty: libc::sigset_t = std::mem::zeroed();
        libc::sigemptyset(&mut empty);
        libc::sigprocmask(libc::SIG_SETMASK, &empty, std::ptr::null_mut());
    }
}

pub(crate) fn pty_resize(master: &PtyMaster, _tree: &Tree, size: PtySize) -> io::Result<()> {
    master.resize(size)
}

pub(crate) fn pty_close(_master: &mut PtyMaster, _tree: &mut Tree) {}

/// See [`crate::PtyProcess::runs_a_command`].
pub(crate) fn pty_runs_a_command(
    master: &PtyMaster,
    tree: &Tree,
    root: u32,
    program: &std::ffi::OsStr,
) -> io::Result<bool> {
    let group = master.foreground_group()?;
    if group != 0 && group != root {
        return Ok(true);
    }
    // A background job, a command of a shell without job control (both in the tree, the
    // prompt in the foreground) or an `exec`ed program (ADR 1251).
    Ok(tree.members()?.iter().any(|m| {
        if m.pid == root {
            !same_program(m.name.as_bytes(), program.as_bytes())
        } else {
            !m.never_owned
        }
    }))
}

/// Whether a process named `name` (Linux `comm`, cut at 15 bytes; macOS `pbi_name`, cut
/// at 32) runs the program whose file name is `program`. Nix's wrappers (`makeWrapper`,
/// `wrapProgram`) `exec` the real binary as `.<program>-wrapped`: that is the program
/// itself, not a command run in its place (ADR 1284).
fn same_program(name: &[u8], program: &[u8]) -> bool {
    let named = |full: &[u8]| name == full || (name.len() >= 15 && full.starts_with(name));
    named(program) || named(&[b".", program, b"-wrapped"].concat())
}

/// `RLIMIT_NOFILE`'s soft limit up to `want` (or the hard limit). See
/// [`crate::raise_open_file_limit`].
pub(crate) fn raise_open_file_limit(want: u64) -> Option<(u64, u64)> {
    let mut lim = libc::rlimit {
        rlim_cur: 0,
        rlim_max: 0,
    };
    // SAFETY: getrlimit writes into a valid rlimit.
    if unsafe { libc::getrlimit(libc::RLIMIT_NOFILE, &mut lim) } != 0 {
        return None;
    }
    let before: u64 = lim.rlim_cur;
    let hard = if lim.rlim_max == libc::RLIM_INFINITY {
        u64::MAX
    } else {
        lim.rlim_max
    };
    let target = want.min(hard);
    if before >= target {
        return Some((before, before));
    }
    lim.rlim_cur = target;
    // SAFETY: setrlimit reads a valid rlimit; the soft limit stays at or below the hard one.
    let after = if unsafe { libc::setrlimit(libc::RLIMIT_NOFILE, &lim) } == 0 {
        target
    } else {
        before
    };
    Some((before, after))
}

#[cfg(test)]
mod program_name_tests {
    use super::same_program;

    #[test]
    fn a_cut_process_name_still_names_its_program() {
        assert!(same_program(b"bash", b"bash"));
        assert!(!same_program(b"sleep", b"bash"));
        assert!(same_program(b"a-very-long-she", b"a-very-long-shell-name"));
        assert!(!same_program(b"short", b"shorter"));
    }

    /// ADR 1284: a Nix wrapper's real binary is the program itself.
    #[test]
    fn a_nix_wrapped_binary_is_its_program() {
        assert!(same_program(b".zsh-wrapped", b"zsh"));
        // Cut at 15 bytes, as `comm` is.
        assert!(same_program(b".nushell-wrappe", b"nushell"));
        assert!(!same_program(b".zsh-wrapped", b"bash"));
        assert!(!same_program(b"zsh-wrapped", b"zsh"));
        assert!(!same_program(b".sleep-wrapped", b"zsh"));
    }
}
