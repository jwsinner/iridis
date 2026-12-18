//! Enumerating the live members of an owned tree.
//!
//! A process belongs to the tree rooted at `leader` if
//! - its process group ID or session ID equals `leader` (a *primary* member), or
//! - it descends, by parent PID, from an owned process (an *escaped* member: it left the
//!   group and session with `setsid`, as every BEAM port program does through
//!   `erl_child_setup`), or
//! - it was seen as an escaped member before (`tracked`, matched by PID and start time) and
//!   is still alive, even though its parent has since exited and it was re-parented.
//!
//! Zombies are dead and are not members. Never-owned processes (`epmd`) are reported as
//! members flagged `never_owned`, and nothing is followed through them. A process that
//! daemonizes (forks, `setsid`, and its parent exits) before ide-proc looks has no owned
//! ancestor left and is not tracked: that is how processes "detach by design" (spec §1.3,
//! ADR 0210).

use std::io;

use super::super::{Member, is_never_owned_bytes};

/// Live members of the tree rooted at `leader`, given the escaped members seen before
/// (`tracked`: `(pid, start)` sorted by PID).
pub(crate) fn members(leader: u32, tracked: &[(u32, u64)]) -> io::Result<Vec<Member>> {
    let mut all = Vec::with_capacity(1024);
    scan(|p| all.push(p))?;
    Ok(select(&[leader], tracked, all))
}

/// One live (non-zombie) process from a process-table scan.
pub(crate) struct Proc {
    pub(crate) pid: u32,
    pub(crate) ppid: u32,
    pub(crate) pgrp: u32,
    pub(crate) session: u32,
    /// Start time, opaque but stable for the process's life (Linux: clock ticks since boot;
    /// macOS: microseconds since the epoch). With the PID it names one process: a reused PID
    /// has a later start time.
    pub(crate) start: u64,
    /// Short name, inline (a scan visits every process; only members get a `String`).
    pub(crate) name: Name,
    /// `epmd` (spec §1.3), decided once per scan.
    pub(crate) never_owned: bool,
}

/// A process's short name, stored inline: Linux `comm` is at most 15 bytes, macOS
/// `pbi_name` at most 32 (longer names are cut).
#[derive(Clone, Copy)]
pub(crate) struct Name {
    len: u8,
    bytes: [u8; 32],
}

impl Name {
    pub(crate) fn new(raw: &[u8]) -> Self {
        let len = raw.len().min(32);
        let mut bytes = [0u8; 32];
        bytes[..len].copy_from_slice(&raw[..len]);
        Self {
            len: len as u8,
            bytes,
        }
    }

    pub(crate) fn as_bytes(&self) -> &[u8] {
        &self.bytes[..usize::from(self.len)]
    }
}

impl Proc {
    pub(crate) fn new(
        pid: u32,
        ppid: u32,
        pgrp: u32,
        session: u32,
        start: u64,
        name: &[u8],
    ) -> Self {
        Self {
            pid,
            ppid,
            pgrp,
            session,
            start,
            name: Name::new(name),
            never_owned: is_never_owned_bytes(name),
        }
    }

    fn into_member(self, escaped: bool) -> Member {
        Member {
            pid: self.pid,
            group: self.pgrp,
            never_owned: self.never_owned,
            console_host: false,
            escaped,
            start: self.start,
            name: String::from_utf8_lossy(self.name.as_bytes()).into_owned(),
        }
    }
}

/// Members of the trees rooted at `roots` (sorted): primary members by group or session,
/// then, to a fixed point, children (by parent PID) of owned processes, processes in a group
/// or session led by an escaped owned process, and `tracked` processes (sorted by PID) that
/// are still the same process (start time). Nothing is followed through a never-owned
/// process. Shared by the IDE and the crash reaper (`reaper.rs`).
pub(crate) fn select(roots: &[u32], tracked: &[(u32, u64)], all: Vec<Proc>) -> Vec<Member> {
    const NO: u8 = 0;
    const PRIMARY: u8 = 1;
    const ESCAPED: u8 = 2;
    let mut state = vec![NO; all.len()];
    // Owned, not never-owned PIDs: parents whose children are owned.
    let mut parents: Vec<u32> = Vec::new();
    // Escaped owned PIDs: leaders whose groups and sessions are owned.
    let mut leaders: Vec<u32> = Vec::new();
    for (i, p) in all.iter().enumerate() {
        let never = p.never_owned;
        if roots.binary_search(&p.pgrp).is_ok() || roots.binary_search(&p.session).is_ok() {
            state[i] = PRIMARY;
        } else if !never
            && tracked
                .binary_search_by_key(&p.pid, |t| t.0)
                .is_ok_and(|k| tracked[k].1 == p.start)
        {
            state[i] = ESCAPED;
            leaders.push(p.pid);
        } else {
            continue;
        }
        if !never {
            parents.push(p.pid);
        }
    }
    parents.sort_unstable();
    leaders.sort_unstable();
    // Each round adds the processes reachable from the previous round's; the depth of a
    // process tree bounds the rounds.
    loop {
        let mut added = false;
        let (n_parents, n_leaders) = (parents.len(), leaders.len());
        for (i, p) in all.iter().enumerate() {
            if state[i] != NO {
                continue;
            }
            let by_parent = parents[..n_parents].binary_search(&p.ppid).is_ok();
            let by_leader = !leaders[..n_leaders].is_empty()
                && (leaders[..n_leaders].binary_search(&p.pgrp).is_ok()
                    || leaders[..n_leaders].binary_search(&p.session).is_ok());
            if by_parent || by_leader {
                state[i] = ESCAPED;
                added = true;
                if !p.never_owned {
                    parents.push(p.pid);
                    leaders.push(p.pid);
                }
            }
        }
        if !added {
            break;
        }
        parents.sort_unstable();
        leaders.sort_unstable();
    }
    all.into_iter()
        .zip(state)
        .filter(|(_, s)| *s != NO)
        .map(|(p, s)| p.into_member(s == ESCAPED))
        .collect()
}

/// Calls `f` for every live process (`/proc/<pid>/stat`).
///
/// Raw `getdents64` and `openat` into stack buffers: a scan visits every process on the
/// machine, and std's `read_dir` allocates a name per entry and `/proc/<pid>/stat` paths
/// would be formatted per process.
#[cfg(any(target_os = "linux", target_os = "android"))]
pub(crate) fn scan(mut f: impl FnMut(Proc)) -> io::Result<()> {
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};

    // SAFETY: plain syscall with a NUL-terminated path.
    let dir = unsafe {
        libc::open(
            c"/proc".as_ptr(),
            libc::O_RDONLY | libc::O_DIRECTORY | libc::O_CLOEXEC,
        )
    };
    if dir < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: a new descriptor we own.
    let dir = unsafe { OwnedFd::from_raw_fd(dir) };
    let mut ents = [0u8; 8192];
    // `pid (comm) state ppid pgrp session ... starttime ...`: comm is at most 15 bytes and
    // the 19 numeric fields up to starttime fit with room to spare.
    let mut buf = [0u8; 512];
    loop {
        // SAFETY: valid buffer and length; `dir` is an open directory.
        let n = unsafe {
            libc::syscall(
                libc::SYS_getdents64,
                dir.as_raw_fd(),
                ents.as_mut_ptr(),
                ents.len(),
            )
        };
        if n < 0 {
            return Err(io::Error::last_os_error());
        }
        if n == 0 {
            return Ok(());
        }
        let ents = &ents[..n as usize];
        let mut off = 0;
        // linux_dirent64: d_ino u64, d_off i64, d_reclen u16, d_type u8, d_name[].
        while off + 19 < ents.len() {
            let reclen = usize::from(u16::from_ne_bytes([ents[off + 16], ents[off + 17]]));
            let name = &ents[off + 19..(off + reclen).min(ents.len())];
            off += reclen.max(1);
            let name = &name[..name.iter().position(|&c| c == 0).unwrap_or(name.len())];
            let Some(pid) = parse_u32(name) else {
                continue;
            };
            // "<pid>/stat\0", relative to /proc.
            let mut path = [0u8; 24];
            path[..name.len()].copy_from_slice(name);
            path[name.len()..name.len() + 6].copy_from_slice(b"/stat\0");
            // SAFETY: NUL-terminated relative path; `dir` is open.
            let fd = unsafe {
                libc::openat(
                    dir.as_raw_fd(),
                    path.as_ptr().cast(),
                    libc::O_RDONLY | libc::O_CLOEXEC,
                )
            };
            if fd < 0 {
                continue; // exited meanwhile, or not readable
            }
            // SAFETY: valid buffer; `fd` is ours and closed right after.
            let got = unsafe {
                let got = libc::read(fd, buf.as_mut_ptr().cast(), buf.len());
                libc::close(fd);
                got
            };
            if got <= 0 {
                continue;
            }
            let Some(stat) = parse_stat(&buf[..got as usize]) else {
                continue;
            };
            if stat.state == b'Z' || stat.state == b'X' {
                continue;
            }
            f(Proc::new(
                pid,
                stat.ppid,
                stat.pgrp,
                stat.session,
                stat.start,
                stat.comm,
            ));
        }
    }
}

/// Start time of the live process `pid` (see `Proc::start`), or `None` if it is gone.
#[cfg(any(target_os = "linux", target_os = "android"))]
pub(crate) fn start_time(pid: u32) -> Option<u64> {
    use std::fmt::Write as _;
    use std::io::Read as _;
    let mut path = String::with_capacity(32);
    let _ = write!(path, "/proc/{pid}/stat");
    let mut buf = [0u8; 512];
    let n = std::fs::File::open(&path)
        .and_then(|mut f| f.read(&mut buf))
        .ok()?;
    let stat = parse_stat(&buf[..n])?;
    (stat.state != b'Z' && stat.state != b'X').then_some(stat.start)
}

/// Start time of the live process `pid` (see `Proc::start`), or `None` if it is gone.
#[cfg(target_os = "macos")]
pub(crate) fn start_time(pid: u32) -> Option<u64> {
    let info = bsd_info(pid as libc::pid_t)?;
    (info.pbi_status != libc::SZOMB).then(|| mac_start(&info))
}

#[cfg(target_os = "macos")]
fn mac_start(info: &libc::proc_bsdinfo) -> u64 {
    info.pbi_start_tvsec
        .wrapping_mul(1_000_000)
        .wrapping_add(info.pbi_start_tvusec)
}

#[cfg(target_os = "macos")]
fn bsd_info(pid: libc::pid_t) -> Option<libc::proc_bsdinfo> {
    use std::mem::{MaybeUninit, size_of};
    let mut info = MaybeUninit::<libc::proc_bsdinfo>::zeroed();
    let size = size_of::<libc::proc_bsdinfo>() as libc::c_int;
    // SAFETY: `info` is a properly sized, writable proc_bsdinfo.
    let got = unsafe {
        libc::proc_pidinfo(
            pid,
            libc::PROC_PIDTBSDINFO,
            0,
            info.as_mut_ptr().cast(),
            size,
        )
    };
    // SAFETY: fully written by proc_pidinfo when it returns the full size.
    (got == size).then(|| unsafe { info.assume_init() })
}

#[cfg(any(target_os = "linux", target_os = "android"))]
struct Stat<'a> {
    comm: &'a [u8],
    state: u8,
    ppid: u32,
    pgrp: u32,
    session: u32,
    start: u64,
}

#[cfg(any(target_os = "linux", target_os = "android"))]
fn parse_stat(b: &[u8]) -> Option<Stat<'_>> {
    let open = b.iter().position(|&c| c == b'(')?;
    let close = b.iter().rposition(|&c| c == b')')?;
    let comm = b.get(open + 1..close)?;
    let mut at = close + 2;
    let state = *b.get(at)?;
    at += 2;
    let (ppid, at) = field_u64(b, at)?;
    let (pgrp, at) = field_u64(b, at)?;
    let (session, mut at) = field_u64(b, at)?;
    // Fields 7..=21 (tty_nr .. itrealvalue), then 22: starttime.
    for _ in 0..15 {
        at += b.get(at..)?.iter().position(|&c| c == b' ')? + 1;
    }
    let (start, _) = field_u64(b, at)?;
    Some(Stat {
        comm,
        state,
        ppid: u32::try_from(ppid).ok()?,
        pgrp: u32::try_from(pgrp).ok()?,
        session: u32::try_from(session).ok()?,
        start,
    })
}

/// The decimal field starting at `at` and the index just past its trailing space.
#[cfg(any(target_os = "linux", target_os = "android"))]
fn field_u64(b: &[u8], at: usize) -> Option<(u64, usize)> {
    let rest = b.get(at..)?;
    let end = rest
        .iter()
        .position(|&c| c == b' ' || c == b'\n')
        .unwrap_or(rest.len());
    Some((parse_u64(&rest[..end])?, at + end + 1))
}

#[cfg(any(target_os = "linux", target_os = "android"))]
fn parse_u32(b: &[u8]) -> Option<u32> {
    if b.len() > 10 {
        return None;
    }
    u32::try_from(parse_u64(b)?).ok()
}

#[cfg(any(target_os = "linux", target_os = "android"))]
fn parse_u64(b: &[u8]) -> Option<u64> {
    if b.is_empty() || b.len() > 20 {
        return None;
    }
    let mut v: u64 = 0;
    for &c in b {
        if !c.is_ascii_digit() {
            return None;
        }
        v = v.checked_mul(10)?.checked_add(u64::from(c - b'0'))?;
    }
    Some(v)
}

/// Calls `f` for every live process (`proc_listallpids` + `proc_pidinfo`).
#[cfg(target_os = "macos")]
pub(crate) fn scan(mut f: impl FnMut(Proc)) -> io::Result<()> {
    use std::mem::size_of;

    // proc_listallpids returns the number of PIDs; size the buffer with headroom and retry
    // if the table grew in between.
    let mut cap = 1024usize;
    let pids = loop {
        let mut pids = vec![0 as libc::pid_t; cap];
        let bytes = (cap * size_of::<libc::pid_t>()) as libc::c_int;
        // SAFETY: the buffer holds `cap` pid_t values and its size is passed in bytes.
        let n = unsafe { libc::proc_listallpids(pids.as_mut_ptr().cast(), bytes) };
        if n < 0 {
            return Err(io::Error::last_os_error());
        }
        let n = n as usize;
        if n < cap {
            pids.truncate(n);
            break pids;
        }
        cap *= 2;
    };
    for pid in pids {
        if pid <= 0 {
            continue;
        }
        let Some(info) = bsd_info(pid) else {
            continue; // exited meanwhile, or not ours to inspect
        };
        if info.pbi_status == libc::SZOMB {
            continue;
        }
        // SAFETY: plain syscall; macOS allows querying any process's session.
        let sid = unsafe { libc::getsid(pid) };
        let name = c_name(&info.pbi_name);
        let name = if name.as_bytes().is_empty() {
            c_name(&info.pbi_comm)
        } else {
            name
        };
        f(Proc::new(
            pid as u32,
            info.pbi_ppid,
            info.pbi_pgid,
            if sid < 0 { 0 } else { sid as u32 },
            mac_start(&info),
            name.as_bytes(),
        ));
    }
    Ok(())
}

/// The NUL-terminated name in `raw`, without copying.
#[cfg(target_os = "macos")]
fn c_name(raw: &[libc::c_char]) -> Name {
    let len = raw.iter().position(|&c| c == 0).unwrap_or(raw.len());
    // SAFETY: c_char and u8 have the same size and alignment.
    let bytes = unsafe { std::slice::from_raw_parts(raw.as_ptr().cast::<u8>(), len) };
    Name::new(bytes)
}

#[cfg(all(test, any(target_os = "linux", target_os = "android")))]
mod tests {
    use super::*;

    #[test]
    fn parses_stat_with_odd_comm() {
        let s = parse_stat(
            b"123 (a) b) c) S 1 456 789 0 -1 4194560 10 0 0 0 1 2 0 0 20 0 1 0 98765 1 2",
        )
        .unwrap();
        assert_eq!(s.comm, b"a) b) c");
        assert_eq!((s.state, s.pgrp, s.session), (b'S', 456, 789));
        assert_eq!(s.start, 98765);
    }

    fn p(pid: u32, ppid: u32, pgrp: u32, session: u32, name: &str) -> Proc {
        Proc::new(
            pid,
            ppid,
            pgrp,
            session,
            u64::from(pid) * 7,
            name.as_bytes(),
        )
    }

    /// (pid, escaped, never_owned), sorted by PID.
    fn picked(roots: &[u32], tracked: &[(u32, u64)], all: Vec<Proc>) -> Vec<(u32, bool, bool)> {
        let mut v: Vec<_> = select(roots, tracked, all)
            .iter()
            .map(|m| (m.pid, m.escaped, m.never_owned))
            .collect();
        v.sort_unstable();
        v
    }

    #[test]
    fn follows_setsid_descendants_but_not_through_epmd() {
        // 10 is the root; 11 is in its group; 12 (erl_child_setup) and its child 13 left
        // with setsid; 14 is epmd under 12; 15 is unrelated; 16 is a child of epmd.
        let all = vec![
            p(10, 1, 10, 5, "beam.smp"),
            p(11, 10, 10, 5, "sh"),
            p(12, 10, 12, 12, "erl_child_setup"),
            p(13, 12, 13, 13, "beam.smp"),
            p(14, 12, 14, 14, "epmd"),
            p(15, 1, 15, 15, "other"),
            p(16, 14, 14, 14, "x"),
        ];
        assert_eq!(
            picked(&[10], &[], all),
            [
                (10, false, false),
                (11, false, false),
                (12, true, false),
                (13, true, false),
                (14, true, true),
            ]
        );
    }

    #[test]
    fn tracked_orphans_and_their_groups_stay_owned() {
        // 20 was a port program under the tree; its parent exited and it was re-parented to
        // 1. 21 is its child, also re-parented, still in 20's group. 22 is a reused PID that
        // was tracked with a different start time. 23 is a daemon (never seen): spared.
        let all = vec![
            p(10, 1, 10, 10, "beam.smp"),
            p(20, 1, 20, 20, "watcher"),
            p(21, 1, 20, 20, "node"),
            p(22, 1, 22, 22, "unrelated"),
            p(23, 1, 23, 23, "daemon"),
        ];
        let tracked = [(20, 140), (22, 1)];
        assert_eq!(
            picked(&[10], &tracked, all),
            [(10, false, false), (20, true, false), (21, true, false)]
        );
    }

    #[test]
    fn primary_members_need_no_live_root() {
        // The root exited; its background child keeps the group alive.
        let all = vec![p(31, 1, 30, 5, "sleep"), p(32, 31, 32, 32, "setsid-child")];
        assert_eq!(
            picked(&[30], &[], all),
            [(31, false, false), (32, true, false)]
        );
    }

    #[test]
    fn finds_own_group() {
        // SAFETY: plain syscall.
        let pgrp = unsafe { libc::getpgrp() } as u32;
        let me = std::process::id();
        let m = members(pgrp, &[]).unwrap();
        assert!(m.iter().any(|m| m.pid == me));
        let start = m.iter().find(|m| m.pid == me).unwrap().start;
        assert!(start > 0);
    }
}
