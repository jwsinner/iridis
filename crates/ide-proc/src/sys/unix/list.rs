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
    use std::fmt::Write as _;
    use std::io::Read as _;
    use std::os::unix::ffi::OsStrExt as _;

    let mut out = Vec::new();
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
        if stat.pgrp == leader || stat.session == leader {
            let comm = String::from_utf8_lossy(stat.comm).into_owned();
            out.push(Member {
                pid,
                group: stat.pgrp,
                never_owned: is_never_owned(&comm),
                console_host: false,
                name: comm,
            });
        }
    }
    Ok(out)
}

#[cfg(any(target_os = "linux", target_os = "android"))]
struct Stat<'a> {
    comm: &'a [u8],
    state: u8,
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
    let _ppid = fields.next()?;
    let pgrp = parse_u32(fields.next()?)?;
    let session = parse_u32(fields.next()?)?;
    Some(Stat {
        comm,
        state,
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
    let mut out = Vec::new();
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
        if info.pbi_pgid != leader && sid != leader as libc::pid_t {
            continue;
        }
        let name = c_name(&info.pbi_name)
            .or_else(|| c_name(&info.pbi_comm))
            .unwrap_or_default();
        out.push(Member {
            pid: pid as u32,
            group: info.pbi_pgid,
            never_owned: is_never_owned(&name),
            console_host: false,
            name,
        });
    }
    Ok(out)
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
    fn finds_own_group() {
        // SAFETY: plain syscall.
        let pgrp = unsafe { libc::getpgrp() } as u32;
        let me = std::process::id();
        let m = members(pgrp).unwrap();
        assert!(m.iter().any(|m| m.pid == me));
    }
}
