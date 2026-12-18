//! Enumerating the live members of an owned tree.
//!
//! A process belongs to the tree rooted at `leader` if its process group ID or session ID
//! equals `leader`. Zombies are dead and are not members. A process that calls `setsid`
//! itself (as `epmd -daemon` does) leaves both and is no longer tracked: that is how
//! processes "detach by design" (spec §1.3).

use std::io;

use super::super::{Member, is_never_owned};

#[cfg(any(target_os = "linux", target_os = "android"))]
pub(crate) fn members(leader: u32) -> io::Result<Vec<Member>> {
    let mut out = Vec::new();
    scan(|p| {
        if p.pgrp == leader || p.session == leader {
            out.push(p.into_member());
        }
    })?;
    Ok(out)
}

/// One live (non-zombie) process from a process-table scan.
struct Proc {
    pid: u32,
    ppid: u32,
    pgrp: u32,
    session: u32,
    name: String,
}

impl Proc {
    fn into_member(self) -> Member {
        Member {
            pid: self.pid,
            group: self.pgrp,
            never_owned: is_never_owned(&self.name),
            console_host: false,
            name: self.name,
        }
    }
}

/// Calls `f` for every live process (`/proc/<pid>/stat`).
#[cfg(any(target_os = "linux", target_os = "android"))]
fn scan(mut f: impl FnMut(Proc)) -> io::Result<()> {
    use std::fmt::Write as _;
    use std::io::Read as _;
    use std::os::unix::ffi::OsStrExt as _;

    let mut path = String::with_capacity(32);
    // `pid (comm) state ppid pgrp session ...`; comm is at most 15 bytes, so the fields we
    // need always fit.
    let mut buf = [0u8; 256];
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
            name: String::from_utf8_lossy(stat.comm).into_owned(),
        });
    }
    Ok(())
}

/// The tree's members plus every live descendant (by parent PID) that left its process
/// group and session, never-owned processes (`epmd`) excluded: the processes whose
/// priority the tree's priority covers.
///
/// Why: the BEAM starts every port program through `erl_child_setup`, which calls
/// `setsid()` for itself and for each program it starts (observed with OTP 29: Expert's
/// engine node runs in a session of its own under the manager node). Those programs are not
/// owned (spec §1.3 defines the tree by group/session), but they do the tree's work, and
/// the forker's own nice value is what later port programs inherit. Best effort: a process
/// whose parent already exited was re-parented and is not found.
pub(crate) fn priority_targets(leader: u32) -> io::Result<Vec<Member>> {
    let mut all = Vec::new();
    scan(|p| all.push(p))?;
    Ok(select_targets(leader, all))
}

fn select_targets(leader: u32, all: Vec<Proc>) -> Vec<Member> {
    let mut picked = vec![false; all.len()];
    let mut pids: Vec<u32> = Vec::new();
    for (i, p) in all.iter().enumerate() {
        if p.pgrp == leader || p.session == leader {
            picked[i] = true;
            pids.push(p.pid);
        }
    }
    pids.sort_unstable();
    // Breadth-first by parent PID; each round adds the children of the previous one.
    loop {
        let mut added = Vec::new();
        for (i, p) in all.iter().enumerate() {
            if !picked[i] && !is_never_owned(&p.name) && pids.binary_search(&p.ppid).is_ok() {
                picked[i] = true;
                added.push(p.pid);
            }
        }
        if added.is_empty() {
            break;
        }
        pids.extend(added);
        pids.sort_unstable();
    }
    all.into_iter()
        .zip(picked)
        .filter_map(|(p, keep)| keep.then(|| p.into_member()))
        .collect()
}

#[cfg(any(target_os = "linux", target_os = "android"))]
struct Stat<'a> {
    comm: &'a [u8],
    state: u8,
    ppid: u32,
    pgrp: u32,
    session: u32,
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
    Some(Stat {
        comm,
        state,
        ppid,
        pgrp,
        session,
    })
}

#[cfg(any(target_os = "linux", target_os = "android"))]
fn parse_u32(b: &[u8]) -> Option<u32> {
    if b.is_empty() || b.len() > 10 {
        return None;
    }
    let mut v: u32 = 0;
    for &c in b {
        if !c.is_ascii_digit() {
            return None;
        }
        v = v.checked_mul(10)?.checked_add(u32::from(c - b'0'))?;
    }
    Some(v)
}

#[cfg(target_os = "macos")]
pub(crate) fn members(leader: u32) -> io::Result<Vec<Member>> {
    let mut out = Vec::new();
    scan(|p| {
        if p.pgrp == leader || p.session == leader {
            out.push(p.into_member());
        }
    })?;
    Ok(out)
}

/// Calls `f` for every live process (`proc_listallpids` + `proc_pidinfo`).
#[cfg(target_os = "macos")]
fn scan(mut f: impl FnMut(Proc)) -> io::Result<()> {
    use std::mem::{MaybeUninit, size_of};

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
        if got != size {
            continue; // exited meanwhile, or not ours to inspect
        }
        // SAFETY: fully written by proc_pidinfo (checked size above).
        let info = unsafe { info.assume_init() };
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
        let s = parse_stat(b"123 (a) b) c) S 1 456 789 0 -1").unwrap();
        assert_eq!(s.comm, b"a) b) c");
        assert_eq!((s.state, s.pgrp, s.session), (b'S', 456, 789));
    }

    #[test]
    fn priority_targets_follow_setsid_descendants() {
        let p = |pid, ppid, pgrp, session, name: &str| Proc {
            pid,
            ppid,
            pgrp,
            session,
            name: name.into(),
        };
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
        let mut got: Vec<u32> = select_targets(10, all).iter().map(|m| m.pid).collect();
        got.sort_unstable();
        assert_eq!(got, [10, 11, 12, 13]);
    }

    #[test]
    fn finds_own_group() {
        // SAFETY: plain syscall.
        let pgrp = unsafe { libc::getpgrp() } as u32;
        let me = std::process::id();
        let m = members(pgrp).unwrap();
        assert!(m.iter().any(|m| m.pid == me));
    }
}
