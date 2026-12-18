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

use super::super::{Member, is_never_owned};

/// Live members of the tree rooted at `leader`, given the escaped members seen before
/// (`tracked`: `(pid, start)` sorted by PID).
pub(crate) fn members(leader: u32, tracked: &[(u32, u64)]) -> io::Result<Vec<Member>> {
    let mut all = Vec::new();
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
    pub(crate) name: String,
}

impl Proc {
    fn into_member(self, escaped: bool) -> Member {
        Member {
            pid: self.pid,
            group: self.pgrp,
            never_owned: is_never_owned(&self.name),
            console_host: false,
            escaped,
            start: self.start,
            name: self.name,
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
        let never = is_never_owned(&p.name);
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
                if !is_never_owned(&p.name) {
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
#[cfg(any(target_os = "linux", target_os = "android"))]
pub(crate) fn scan(mut f: impl FnMut(Proc)) -> io::Result<()> {
    use std::fmt::Write as _;
    use std::io::Read as _;
    use std::os::unix::ffi::OsStrExt as _;

    let mut path = String::with_capacity(32);
    // `pid (comm) state ppid pgrp session ... starttime ...`: comm is at most 15 bytes and
    // the 19 numeric fields up to starttime fit with room to spare.
    let mut buf = [0u8; 512];
    for entry in std::fs::read_dir("/proc")? {
        let Ok(entry) = entry else { continue };
        let name = entry.file_name();
        let Some(pid) = parse_u32(name.as_bytes()) else {
            continue;
        };
        path.clear();
        let _ = write!(path, "/proc/{pid}/stat");
        let n = match std::fs::File::open(&path).and_then(|mut f| f.read(&mut buf)) {
            Ok(n) => n,
            Err(_) => continue, // exited meanwhile, or not readable
        };
        let Some(stat) = parse_stat(&buf[..n]) else {
            continue;
        };
        if stat.state == b'Z' || stat.state == b'X' {
            continue;
        }
        f(Proc {
            pid,
            ppid: stat.ppid,
            pgrp: stat.pgrp,
            session: stat.session,
            start: stat.start,
            name: String::from_utf8_lossy(stat.comm).into_owned(),
        });
    }
    Ok(())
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
    let mut fields = b.get(close + 2..)?.split(|&c| c == b' ');
    let state = *fields.next()?.first()?;
    let ppid = parse_u32(fields.next()?)?;
    let pgrp = parse_u32(fields.next()?)?;
    let session = parse_u32(fields.next()?)?;
    // Fields 7..=21 (tty_nr .. itrealvalue), then 22: starttime.
    let start = parse_u64(fields.nth(15)?)?;
    Some(Stat {
        comm,
        state,
        ppid,
        pgrp,
        session,
        start,
    })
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
        let name = c_name(&info.pbi_name)
            .or_else(|| c_name(&info.pbi_comm))
            .unwrap_or_default();
        f(Proc {
            pid: pid as u32,
            ppid: info.pbi_ppid,
            pgrp: info.pbi_pgid,
            session: if sid < 0 { 0 } else { sid as u32 },
            start: mac_start(&info),
            name,
        });
    }
    Ok(())
}

#[cfg(target_os = "macos")]
fn c_name(raw: &[libc::c_char]) -> Option<String> {
    let bytes: Vec<u8> = raw
        .iter()
        .take_while(|&&c| c != 0)
        .map(|&c| c as u8)
        .collect();
    (!bytes.is_empty()).then(|| String::from_utf8_lossy(&bytes).into_owned())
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
        Proc {
            pid,
            ppid,
            pgrp,
            session,
            start: u64::from(pid) * 7,
            name: name.into(),
        }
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
