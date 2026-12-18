//! Unix (Linux, macOS): process groups and sessions, signals, nice/darwin background.

mod list;
mod pty;

use std::io;
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::process::{Child, ChildStderr, ChildStdin, ChildStdout};
use std::time::Duration;

use super::Member;
use crate::record::ExitInfo;
use crate::spec::{CommandSpec, std_stdio};
use crate::{Priority, PtySize};

pub(crate) use pty::{PtyMaster, PtyRead, PtyWrite};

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
/// PID.
///
/// Invariant: the kernel does not reuse a PID while a process group or session with that ID
/// still has members, so `leader` keeps naming this tree even after the root is reaped.
pub(crate) struct Tree {
    leader: u32,
    pty: bool,
}

impl Tree {
    pub(crate) fn members(&self) -> io::Result<Vec<Member>> {
        list::members(self.leader)
    }

    /// Asks the tree to exit. Returns true if at least one signal was delivered (or there
    /// was nothing left to signal).
    pub(crate) fn graceful(&mut self, members: &[Member]) -> bool {
        if members.iter().all(|m| m.never_owned) {
            return true;
        }
        let mut sent = false;
        if self.pty {
            // Terminal hang-up: what closing a terminal window does. Interactive shells
            // ignore SIGTERM but exit (and hang up their jobs) on SIGHUP.
            sent |= signal_members(members, libc::SIGHUP);
        }
        sent |= signal_members(members, libc::SIGTERM);
        // Stopped processes (Ctrl+Z) cannot act on SIGTERM until continued.
        signal_members(members, libc::SIGCONT);
        sent
    }

    /// Repeats SIGTERM (see `StopOptions::resend`).
    pub(crate) fn resend_graceful(&mut self, members: &[Member]) {
        signal_members(members, libc::SIGTERM);
    }

    /// SIGKILL to the tree. `_settle` is unused: a killed process is a zombie (filtered
    /// from listings) as soon as the signal is delivered.
    pub(crate) fn force(&mut self, members: &[Member], _settle: Duration) -> io::Result<()> {
        signal_members(members, libc::SIGKILL);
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

    pub(crate) fn raw_priority(&self) -> io::Result<RawPriority> {
        get_raw_priority(self.leader)
    }

    /// Processes a priority change applies to: the members plus descendants that left the
    /// group and session (`list::priority_targets`).
    pub(crate) fn priority_targets(&self) -> io::Result<Vec<Member>> {
        list::priority_targets(self.leader)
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
}

/// Sends `sig` to every owned member. Whole process groups are signalled with `killpg`
/// (atomic with respect to forks inside the group); a group that also contains a
/// never-owned process is signalled process by process so that process is spared.
fn signal_members(members: &[Member], sig: libc::c_int) -> bool {
    let mut groups: Vec<u32> = members
        .iter()
        .filter(|m| !m.never_owned)
        .map(|m| m.group)
        .collect();
    groups.sort_unstable();
    groups.dedup();
    let mut sent = false;
    for g in groups {
        let shared = members.iter().any(|m| m.group == g && m.never_owned);
        if shared {
            for m in members.iter().filter(|m| m.group == g && !m.never_owned) {
                // SAFETY: plain syscall.
                sent |= unsafe { libc::kill(m.pid as libc::pid_t, sig) } == 0;
            }
        } else {
            // SAFETY: plain syscall.
            sent |= unsafe { libc::killpg(g as libc::pid_t, sig) } == 0;
        }
    }
    sent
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
        tree: Tree {
            leader: pid,
            pty: false,
        },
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
    // SAFETY: the closure only calls async-signal-safe functions (setsid, ioctl).
    unsafe {
        cmd.pre_exec(|| {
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
    Ok((
        Leader { child },
        Tree {
            leader: pid,
            pty: true,
        },
        master,
    ))
}

pub(crate) fn pty_resize(master: &PtyMaster, _tree: &Tree, size: PtySize) -> io::Result<()> {
    master.resize(size)
}

pub(crate) fn pty_close(_master: &mut PtyMaster, _tree: &mut Tree) {}
