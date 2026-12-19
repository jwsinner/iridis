//! Processes seen from outside the app: the table (Linux `/proc`, else `ps`), an app's
//! descendants, liveness, resource use, and killing one process by pid. Only pids this
//! harness started, or that descend from them, are ever signalled.

use std::process::Command;

use crate::util::Res;

/// One process.
#[derive(Clone, Debug)]
pub struct Proc {
    pub pid: u32,
    pub ppid: u32,
    /// Command line (Linux: from `/proc/<pid>/cmdline`, NUL as space).
    pub args: String,
    /// Zombie (exited, not reaped yet).
    pub zombie: bool,
}

/// Every process visible to us.
pub fn table() -> Vec<Proc> {
    #[cfg(target_os = "linux")]
    {
        let Ok(rd) = std::fs::read_dir("/proc") else {
            return Vec::new();
        };
        rd.flatten()
            .filter_map(|e| e.file_name().to_str()?.parse::<u32>().ok())
            .filter_map(|pid| {
                let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
                // `pid (comm) state ppid …`; comm may hold spaces and parentheses.
                let rest = &stat[stat.rfind(')')? + 2..];
                let mut f = rest.split(' ');
                let state = f.next()?;
                let ppid = f.next()?.parse().ok()?;
                let args = std::fs::read(format!("/proc/{pid}/cmdline"))
                    .map(|b| {
                        String::from_utf8_lossy(&b)
                            .trim_end_matches('\0')
                            .replace('\0', " ")
                    })
                    .unwrap_or_default();
                Some(Proc {
                    pid,
                    ppid,
                    args,
                    zombie: state == "Z",
                })
            })
            .collect()
    }
    #[cfg(not(target_os = "linux"))]
    {
        let Ok(out) = Command::new("ps")
            .args(["-A", "-o", "pid=,ppid=,stat=,args="])
            .output()
        else {
            return Vec::new();
        };
        parse_ps(&String::from_utf8_lossy(&out.stdout))
    }
}

/// Rows of `ps -A -o pid=,ppid=,stat=,args=`.
#[cfg_attr(target_os = "linux", allow(dead_code))]
fn parse_ps(text: &str) -> Vec<Proc> {
    text.lines()
        .filter_map(|l| {
            let mut f = l.split_whitespace();
            let pid = f.next()?.parse().ok()?;
            let ppid = f.next()?.parse().ok()?;
            let stat = f.next()?;
            Some(Proc {
                pid,
                ppid,
                args: f.collect::<Vec<_>>().join(" "),
                zombie: stat.starts_with('Z'),
            })
        })
        .collect()
}

/// The live (non-zombie) descendants of `root`, from one table.
pub fn descendants(root: u32) -> Vec<Proc> {
    descendants_in(&table(), root)
}

fn descendants_in(t: &[Proc], root: u32) -> Vec<Proc> {
    let mut out: Vec<Proc> = Vec::new();
    let mut frontier = vec![root];
    while let Some(p) = frontier.pop() {
        for c in t.iter().filter(|c| c.ppid == p && !c.zombie) {
            if !out.iter().any(|o| o.pid == c.pid) {
                out.push(c.clone());
                frontier.push(c.pid);
            }
        }
    }
    out
}

/// Whether `pid` is alive (and not a zombie). On Linux with pid reuse, `args` must also
/// still match when given.
pub fn alive(p: &Proc) -> bool {
    table()
        .iter()
        .any(|q| q.pid == p.pid && !q.zombie && (q.args == p.args || p.args.is_empty()))
}

/// SIGKILL to one pid (Unix `kill -9`; Windows `taskkill /F /PID`).
pub fn kill9(pid: u32) -> Res<()> {
    let st = if cfg!(windows) {
        Command::new("taskkill")
            .args(["/F", "/PID", &pid.to_string()])
            .status()
    } else {
        Command::new("kill").args(["-9", &pid.to_string()]).status()
    };
    match st {
        Ok(s) if s.success() => Ok(()),
        Ok(s) => Err(format!("kill -9 {pid}: {s}")),
        Err(e) => Err(format!("kill -9 {pid}: {e}")),
    }
}

/// Resident memory (KiB), open handles and threads of `pid`, when the platform tells us.
#[derive(Clone, Copy, Debug, Default)]
pub struct Usage {
    pub rss_kib: Option<u64>,
    pub fds: Option<u64>,
    pub threads: Option<u64>,
}

/// Resource use of one process (Linux `/proc`; macOS `ps` for RSS and threads and `lsof`
/// for handles; elsewhere nothing).
pub fn usage(pid: u32) -> Usage {
    #[cfg(target_os = "linux")]
    {
        let status = std::fs::read_to_string(format!("/proc/{pid}/status")).unwrap_or_default();
        let field = |k: &str| {
            status
                .lines()
                .find(|l| l.starts_with(k))
                .and_then(|l| l.split_whitespace().nth(1))
                .and_then(|v| v.parse::<u64>().ok())
        };
        let fds = std::fs::read_dir(format!("/proc/{pid}/fd"))
            .ok()
            .map(|d| d.count() as u64);
        Usage {
            rss_kib: field("VmRSS:"),
            fds,
            threads: field("Threads:"),
        }
    }
    #[cfg(target_os = "macos")]
    {
        let rss_kib = Command::new("ps")
            .args(["-o", "rss=", "-p", &pid.to_string()])
            .output()
            .ok()
            .and_then(|o| String::from_utf8_lossy(&o.stdout).trim().parse().ok());
        let threads = Command::new("ps")
            .args(["-M", "-p", &pid.to_string()])
            .output()
            .ok()
            .map(|o| {
                String::from_utf8_lossy(&o.stdout)
                    .lines()
                    .count()
                    .saturating_sub(1) as u64
            });
        let fds = Command::new("lsof")
            .args(["-n", "-P", "-p", &pid.to_string()])
            .output()
            .ok()
            .map(|o| {
                String::from_utf8_lossy(&o.stdout)
                    .lines()
                    .count()
                    .saturating_sub(1) as u64
            });
        Usage {
            rss_kib,
            fds,
            threads,
        }
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    {
        let _ = pid;
        Usage::default()
    }
}

/// Short form of a command line for reports.
pub fn short(args: &str) -> String {
    let mut s: String = args.chars().take(120).collect();
    if args.chars().count() > 120 {
        s.push('…');
    }
    s
}

/// Whether a command line is `epmd` (never ours to kill: spec §9.2).
pub fn is_epmd(args: &str) -> bool {
    args.split_whitespace()
        .next()
        .is_some_and(|a| a.ends_with("epmd") || a.ends_with("epmd.exe"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ps_rows_parse_and_descendants_skip_zombies_and_strangers() {
        let t = parse_ps(
            "  10     1 S    /app/iridis --x\n  11    10 S    beam.smp -- mix run\n\
             12    11 Z    [sh] <defunct>\n  13    11 S    erl_child_setup 1024\n\
             14     1 S    epmd -daemon\n  15    13 R    sh -c make\nbad line\n",
        );
        assert_eq!(t.len(), 6);
        assert_eq!(t[1].args, "beam.smp -- mix run");
        assert!(t[2].zombie);
        let d: Vec<u32> = descendants_in(&t, 10).iter().map(|p| p.pid).collect();
        assert_eq!(d, vec![11, 13, 15]);
        assert!(is_epmd(&t[4].args));
        assert!(!is_epmd("/usr/bin/beam.smp -- epmd"));
    }
}
