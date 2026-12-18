//! Crash cleanup on Unix (ADR 0211): owned trees must not outlive the IDE, even when it is
//! killed with SIGKILL. Windows gets this from `KILL_ON_JOB_CLOSE`; Unix has no equivalent,
//! so a small watchdog process, the *reaper*, does it.
//!
//! - **Start:** lazily, at the first owned spawn (an untrusted project spawns nothing, so it
//!   has no reaper either). The reaper is this same executable, started again with
//!   `__IRIDIS_PROC_REAPER_PARENT=<IDE pid>`; a constructor in this module (`.init_array`
//!   on Linux, `__mod_init_func` on macOS) sees the variable and runs the reaper *before
//!   `main`*, so no binary that links ide-proc needs a hook in its `main`. Its stdin is one
//!   end of a socket pair, its process group is its own (terminal Ctrl+C to the IDE's group
//!   does not reach it) and it ignores SIGINT, SIGHUP and SIGTERM.
//! - **Messages:** fixed 24-byte records, one `send` each (`SOCK_SEQPACKET` on Linux, so
//!   records stay whole; a magic number guards `SOCK_STREAM` on macOS): register a root,
//!   unregister it, track an escaped member (`setsid` descendant) by PID and start time.
//!   Sending never blocks; a full socket drops the record.
//! - **IDE death:** Linux: a pidfd of the IDE becomes readable (fallback: `getppid` changes,
//!   checked every second). macOS: kqueue `EVFILT_PROC`/`NOTE_EXIT` on the IDE. Socket EOF
//!   also counts on both.
//! - **Cleanup:** the same member rule as the IDE (`list::select`): SIGTERM to the primary
//!   members, then to escaped members once the primary ones are gone, up to [`GRACE`]; then
//!   SIGSTOP everything owned, rescan until no new process appears, SIGKILL, bounded by
//!   [`KILL_BOUND`]. `epmd` and processes that daemonized before are left alone. Then the
//!   reaper exits.
//!
//! PID reuse: the reaper reads each root's start time when it registers it. At cleanup a
//! root whose PID now names a process with another start time is skipped; a root with no
//! live process keeps its group and session ID (the kernel does not reuse a PID while a
//! group or session with that ID has members).

use std::ffi::CStr;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use super::list;

/// Environment variable naming the IDE's PID; set only on the reaper's command.
const PARENT_ENV: &CStr = c"__IRIDIS_PROC_REAPER_PARENT";

/// Set to `0` or `off` to start no reaper (debugging only: trees then survive an IDE crash).
const OFF_ENV: &str = "IRIDIS_PROC_CRASH_CLEANUP";

/// After the IDE dies: how long owned processes get to exit after SIGTERM.
pub(crate) const GRACE: Duration = Duration::from_secs(1);

/// After the grace period: bound on freezing and killing what is left.
pub(crate) const KILL_BOUND: Duration = Duration::from_secs(2);

const MAGIC: u32 = 0x4952_5031; // "IRP1"
const OP_REGISTER: u32 = 1;
const OP_UNREGISTER: u32 = 2;
const OP_TRACK: u32 = 3;
const RECORD: usize = 24;

/// Set by the constructor in every process that links this module. If it is false the
/// constructor was not linked in, and re-executing this binary would run its `main`: then
/// no reaper is started.
static CTOR_RAN: AtomicBool = AtomicBool::new(false);

/// The IDE side of the link, created by the first `register`.
static LINK: OnceLock<Option<Link>> = OnceLock::new();

/// The reaper has gone away (it was killed): stop sending.
static DEAD: AtomicBool = AtomicBool::new(false);

struct Link {
    fd: OwnedFd,
    pid: u32,
}

/// Whether a reaper covers this IDE's trees right now.
pub(crate) fn active() -> bool {
    LINK.get().is_some_and(Option::is_some) && !DEAD.load(Ordering::Relaxed)
}

/// A new owned tree rooted at `root` (starts the reaper on first use).
pub(crate) fn register(root: u32) {
    if LINK.get_or_init(start).is_some() {
        send(OP_REGISTER, root, 0, 0);
    }
}

/// The tree rooted at `root` is finished.
pub(crate) fn unregister(root: u32) {
    send(OP_UNREGISTER, root, 0, 0);
}

/// An escaped member of the tree rooted at `root`.
pub(crate) fn track(root: u32, pid: u32, start: u64) {
    send(OP_TRACK, root, pid, start);
}

fn send(op: u32, root: u32, pid: u32, start: u64) {
    let Some(Some(link)) = LINK.get() else {
        return;
    };
    if DEAD.load(Ordering::Relaxed) {
        return;
    }
    let mut rec = [0u8; RECORD];
    rec[0..4].copy_from_slice(&MAGIC.to_ne_bytes());
    rec[4..8].copy_from_slice(&op.to_ne_bytes());
    rec[8..12].copy_from_slice(&root.to_ne_bytes());
    rec[12..16].copy_from_slice(&pid.to_ne_bytes());
    rec[16..24].copy_from_slice(&start.to_ne_bytes());
    #[cfg(any(target_os = "linux", target_os = "android"))]
    let flags = libc::MSG_NOSIGNAL | libc::MSG_DONTWAIT;
    #[cfg(target_os = "macos")]
    let flags = 0; // the socket is non-blocking and has SO_NOSIGPIPE
    loop {
        // SAFETY: `rec` is a valid buffer of RECORD bytes; the descriptor is ours.
        let n = unsafe { libc::send(link.fd.as_raw_fd(), rec.as_ptr().cast(), RECORD, flags) };
        if n == RECORD as isize {
            return;
        }
        if n < 0 {
            match std::io::Error::last_os_error().raw_os_error() {
                Some(libc::EINTR) => continue,
                // The reaper is behind; this record is lost (its tree is not covered).
                Some(libc::EAGAIN) => return,
                _ => {}
            }
        }
        // Gone (EPIPE, ECONNRESET) or a partial record: never send again, so the reaper
        // never parses a record that was cut short. Collect it if it exited.
        DEAD.store(true, Ordering::Relaxed);
        let mut status = 0;
        // SAFETY: our own child, never waited for elsewhere.
        unsafe { libc::waitpid(link.pid as libc::pid_t, &mut status, libc::WNOHANG) };
        return;
    }
}

/// Starts the reaper, or `None` if it is disabled or cannot run.
fn start() -> Option<Link> {
    if std::env::var(OFF_ENV).is_ok_and(|v| v == "0" || v.eq_ignore_ascii_case("off")) {
        return None;
    }
    // Keeps this object, and with it the `#[used]` constructor entry `INIT`, in the link.
    // Refer to the function, not to `INIT`: Apple's linker moves `__mod_init_func` entries
    // into `__init_offsets` and drops the section, so `INIT` has no address to resolve.
    let _ = std::hint::black_box(init as extern "C" fn());
    if !CTOR_RAN.load(Ordering::Relaxed) {
        return None;
    }
    let (ours, theirs) = socket_pair()?;
    let exe = reaper_exe()?;
    let mut cmd = std::process::Command::new(exe);
    use std::os::unix::process::CommandExt as _;
    cmd.arg0("iridis-proc-reaper")
        .env(
            PARENT_ENV.to_str().unwrap_or_default(),
            std::process::id().to_string(),
        )
        .stdin(std::process::Stdio::from(theirs))
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .current_dir("/")
        .process_group(0);
    let child = cmd.spawn().ok()?;
    Some(Link {
        fd: ours,
        pid: child.id(),
    })
}

/// This executable. On Linux a replaced or deleted binary is still reachable as
/// `/proc/self/exe` (same inode); `current_exe` is preferred because Valgrind maps it to the
/// client program.
fn reaper_exe() -> Option<std::path::PathBuf> {
    let exe = std::env::current_exe().ok()?;
    #[cfg(any(target_os = "linux", target_os = "android"))]
    if !exe.is_file() {
        return Some("/proc/self/exe".into());
    }
    Some(exe)
}

/// `(ours, theirs)`: close-on-exec, ours never raises SIGPIPE and never blocks.
fn socket_pair() -> Option<(OwnedFd, OwnedFd)> {
    let mut fds = [0 as libc::c_int; 2];
    #[cfg(any(target_os = "linux", target_os = "android"))]
    let ty = libc::SOCK_SEQPACKET | libc::SOCK_CLOEXEC;
    #[cfg(target_os = "macos")]
    let ty = libc::SOCK_STREAM;
    // SAFETY: valid out-array of two descriptors.
    if unsafe { libc::socketpair(libc::AF_UNIX, ty, 0, fds.as_mut_ptr()) } != 0 {
        return None;
    }
    // SAFETY: both descriptors are new and ours.
    let (ours, theirs) = unsafe { (OwnedFd::from_raw_fd(fds[0]), OwnedFd::from_raw_fd(fds[1])) };
    #[cfg(target_os = "macos")]
    {
        let one: libc::c_int = 1;
        // SAFETY: plain fcntl/setsockopt calls on our descriptors with valid arguments.
        unsafe {
            for fd in [ours.as_raw_fd(), theirs.as_raw_fd()] {
                libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC);
            }
            libc::setsockopt(
                ours.as_raw_fd(),
                libc::SOL_SOCKET,
                libc::SO_NOSIGPIPE,
                (&one as *const libc::c_int).cast(),
                size_of::<libc::c_int>() as libc::socklen_t,
            );
            let fl = libc::fcntl(ours.as_raw_fd(), libc::F_GETFL);
            libc::fcntl(ours.as_raw_fd(), libc::F_SETFL, fl | libc::O_NONBLOCK);
        }
    }
    Some((ours, theirs))
}

// ---- The reaper process --------------------------------------------------------------

/// Runs before `main` in every process that links ide-proc. Costs one `getenv` unless this
/// process is a reaper, in which case it never returns.
extern "C" fn init() {
    CTOR_RAN.store(true, Ordering::Relaxed);
    // SAFETY: getenv before main; nothing else touches the environment yet.
    let v = unsafe { libc::getenv(PARENT_ENV.as_ptr()) };
    if v.is_null() {
        return;
    }
    // SAFETY: getenv returned a NUL-terminated string.
    let parent = unsafe { CStr::from_ptr(v) }
        .to_str()
        .ok()
        .and_then(|s| s.parse::<u32>().ok());
    if let Some(parent) = parent {
        run(parent);
    }
    // SAFETY: plain syscall; the reaper never runs `main`.
    unsafe { libc::_exit(0) }
}

#[used]
#[cfg_attr(
    any(target_os = "linux", target_os = "android"),
    unsafe(link_section = ".init_array")
)]
#[cfg_attr(
    target_os = "macos",
    unsafe(link_section = "__DATA,__mod_init_func,mod_init_funcs")
)]
static INIT: extern "C" fn() = init;

/// What the IDE has told the reaper.
#[derive(Default)]
struct State {
    /// `(root, start time when registered)`; `None` if the root was already gone.
    roots: Vec<(u32, Option<u64>)>,
    /// `(root, pid, start)` of escaped members.
    tracked: Vec<(u32, u32, u64)>,
    /// Bytes of a record not yet complete.
    partial: Vec<u8>,
    /// A record failed its magic check: everything after it is ignored.
    desync: bool,
}

impl State {
    fn apply(&mut self, bytes: &[u8]) {
        if self.desync {
            return;
        }
        self.partial.extend_from_slice(bytes);
        let whole = self.partial.len() / RECORD * RECORD;
        let mut at = 0;
        while at < whole {
            let r = &self.partial[at..at + RECORD];
            at += RECORD;
            let u32_at = |i: usize| u32::from_ne_bytes([r[i], r[i + 1], r[i + 2], r[i + 3]]);
            if u32_at(0) != MAGIC {
                self.desync = true;
                break;
            }
            let (op, root, pid) = (u32_at(4), u32_at(8), u32_at(12));
            let mut start = [0u8; 8];
            start.copy_from_slice(&r[16..24]);
            let start = u64::from_ne_bytes(start);
            match op {
                OP_REGISTER => {
                    self.roots.retain(|r| r.0 != root);
                    self.roots.push((root, list::start_time(root)));
                }
                OP_UNREGISTER => {
                    self.roots.retain(|r| r.0 != root);
                    self.tracked.retain(|t| t.0 != root);
                }
                OP_TRACK if !self.tracked.contains(&(root, pid, start)) => {
                    self.tracked.push((root, pid, start));
                }
                _ => {}
            }
        }
        self.partial.drain(..at);
    }
}

enum Read {
    Eof,
    Later,
}

/// Reads everything available on stdin into `st`.
fn read_input(st: &mut State) -> Read {
    let mut buf = [0u8; 4096];
    loop {
        // SAFETY: valid buffer; fd 0 is the socket (non-blocking).
        let n = unsafe { libc::read(0, buf.as_mut_ptr().cast(), buf.len()) };
        if n > 0 {
            st.apply(&buf[..n as usize]);
            continue;
        }
        if n == 0 {
            return Read::Eof;
        }
        match std::io::Error::last_os_error().raw_os_error() {
            Some(libc::EINTR) => continue,
            Some(libc::EAGAIN) => return Read::Later,
            _ => return Read::Eof,
        }
    }
}

/// The reaper's life: wait for the IDE to die, clean up, exit.
fn run(parent: u32) {
    // SAFETY: plain libc calls on our own process before main; no other threads exist.
    unsafe {
        for sig in [libc::SIGINT, libc::SIGHUP, libc::SIGTERM, libc::SIGPIPE] {
            libc::signal(sig, libc::SIG_IGN);
        }
        #[cfg(any(target_os = "linux", target_os = "android"))]
        libc::prctl(libc::PR_SET_NAME, c"iridis-reaper".as_ptr());
        let fl = libc::fcntl(0, libc::F_GETFL);
        libc::fcntl(0, libc::F_SETFL, fl | libc::O_NONBLOCK);
    }
    let mut st = State::default();
    wait_for_parent(parent, &mut st);
    read_input(&mut st);
    cleanup(&st);
}

fn parent_alive(parent: u32) -> bool {
    // SAFETY: plain syscall.
    (unsafe { libc::getppid() }) as u32 == parent
}

#[cfg(any(target_os = "linux", target_os = "android"))]
fn wait_for_parent(parent: u32, st: &mut State) {
    // A pidfd opened while the IDE is still our parent names the IDE (it cannot have been
    // reaped and its PID reused while we are its child).
    let pidfd = super::pidfd::open_raw(parent);
    if !parent_alive(parent) {
        return;
    }
    loop {
        let mut fds = [
            libc::pollfd {
                fd: 0,
                events: libc::POLLIN,
                revents: 0,
            },
            libc::pollfd {
                fd: pidfd.as_ref().map_or(-1, |f| f.as_raw_fd()),
                events: libc::POLLIN,
                revents: 0,
            },
        ];
        let timeout = if pidfd.is_some() { -1 } else { 1000 };
        // SAFETY: valid array of two pollfd entries.
        let rc = unsafe { libc::poll(fds.as_mut_ptr(), 2, timeout) };
        if rc > 0 && fds[0].revents != 0 && matches!(read_input(st), Read::Eof) {
            return;
        }
        if rc > 0 && fds[1].revents != 0 {
            return;
        }
        if pidfd.is_none() && !parent_alive(parent) {
            return;
        }
    }
}

#[cfg(target_os = "macos")]
fn wait_for_parent(parent: u32, st: &mut State) {
    // SAFETY: plain syscalls; the kevent structures are fully initialized.
    unsafe {
        let kq = libc::kqueue();
        if kq < 0 {
            // No kqueue: poll the parent PID once a second.
            while parent_alive(parent) {
                if matches!(read_input(st), Read::Eof) {
                    return;
                }
                std::thread::sleep(Duration::from_secs(1));
            }
            return;
        }
        let mut ch: [libc::kevent; 2] = std::mem::zeroed();
        ch[0].ident = 0;
        ch[0].filter = libc::EVFILT_READ;
        ch[0].flags = libc::EV_ADD;
        ch[1].ident = parent as libc::uintptr_t;
        ch[1].filter = libc::EVFILT_PROC;
        ch[1].flags = libc::EV_ADD;
        ch[1].fflags = libc::NOTE_EXIT;
        let rc = libc::kevent(
            kq,
            ch.as_ptr(),
            2,
            std::ptr::null_mut(),
            0,
            std::ptr::null(),
        );
        // ESRCH registering NOTE_EXIT: the IDE is already gone.
        if rc < 0 || !parent_alive(parent) {
            libc::close(kq);
            return;
        }
        let timeout = libc::timespec {
            tv_sec: 1,
            tv_nsec: 0,
        };
        loop {
            let mut ev: libc::kevent = std::mem::zeroed();
            let n = libc::kevent(kq, std::ptr::null(), 0, &mut ev, 1, &timeout);
            if n > 0 {
                if ev.filter == libc::EVFILT_PROC {
                    break;
                }
                if ev.filter == libc::EVFILT_READ && matches!(read_input(st), Read::Eof) {
                    break;
                }
            }
            if !parent_alive(parent) {
                break;
            }
        }
        libc::close(kq);
    }
}

/// Stops everything the IDE owned (see the module docs).
fn cleanup(st: &State) {
    if st.roots.is_empty() && st.tracked.is_empty() {
        return;
    }
    let mut known: Vec<(u32, u64)> = st.tracked.iter().map(|t| (t.1, t.2)).collect();
    known.sort_unstable();
    known.dedup();

    let grace_end = Instant::now() + GRACE;
    let mut escaped_asked = false;
    let mut first = true;
    while Instant::now() < grace_end {
        if !first {
            std::thread::sleep(Duration::from_millis(20));
        }
        let m = snapshot(st, &mut known);
        let primary: Vec<u32> = owned(&m, Some(false));
        let escaped: Vec<u32> = owned(&m, Some(true));
        if primary.is_empty() && escaped.is_empty() {
            return;
        }
        if first {
            signal_all(&primary, libc::SIGTERM);
            signal_all(&primary, libc::SIGCONT);
            first = false;
        }
        if primary.is_empty() && !escaped_asked {
            signal_all(&escaped, libc::SIGTERM);
            signal_all(&escaped, libc::SIGCONT);
            escaped_asked = true;
        }
    }

    // Freeze, then kill: a stopped process cannot fork, so once a rescan finds nothing new
    // the SIGKILL round leaves nothing behind.
    let end = Instant::now() + KILL_BOUND;
    while Instant::now() < end {
        let before = owned(&snapshot(st, &mut known), None);
        if before.is_empty() {
            return;
        }
        signal_all(&before, libc::SIGSTOP);
        let after = owned(&snapshot(st, &mut known), None);
        if after.iter().all(|p| before.contains(p)) {
            signal_all(&after, libc::SIGKILL);
            std::thread::sleep(Duration::from_millis(5));
        }
    }
}

/// Current members of every registered tree; adds escaped members to `known` (sorted).
fn snapshot(st: &State, known: &mut Vec<(u32, u64)>) -> Vec<super::Member> {
    let mut all = Vec::new();
    if list::scan(|p| all.push(p)).is_err() {
        return Vec::new();
    }
    let mut roots: Vec<u32> = st
        .roots
        .iter()
        .filter(|(root, start)| match all.iter().find(|p| p.pid == *root) {
            Some(p) => *start == Some(p.start),
            None => true,
        })
        .map(|r| r.0)
        .collect();
    roots.sort_unstable();
    let members = list::select(&roots, known, all);
    let mut grew = false;
    for m in members.iter().filter(|m| m.escaped && !m.never_owned) {
        if known.binary_search(&(m.pid, m.start)).is_err() {
            known.push((m.pid, m.start));
            grew = true;
        }
    }
    if grew {
        known.sort_unstable();
    }
    members
}

/// PIDs of owned members: escaped ones (`Some(true)`), primary ones (`Some(false)`) or all.
fn owned(members: &[super::Member], escaped: Option<bool>) -> Vec<u32> {
    members
        .iter()
        .filter(|m| m.owned() && escaped.is_none_or(|e| m.escaped == e))
        .map(|m| m.pid)
        .collect()
}

fn signal_all(pids: &[u32], sig: libc::c_int) {
    for &pid in pids {
        // SAFETY: plain syscall; the PID was listed a moment ago.
        unsafe { libc::kill(pid as libc::pid_t, sig) };
    }
}
