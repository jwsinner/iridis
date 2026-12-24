//! What a process holds, by kind, read from outside (Linux `/proc`; ADR 1170): its open
//! handles by what they point at (ptys, pipes, sockets, inotify instances, GPU devices),
//! the inotify watches those instances hold, its threads by name, and its descendants by
//! kind (shells, BEAMs, Expert, git). The soak samples these beside memory so a leak in a
//! terminal, the watcher or a child is named, not only counted.
//!
//! Elsewhere every reading is empty: the soak's other series still come from
//! [`super::procs::usage`].

use std::collections::BTreeMap;

use super::procs::Proc;

/// Open handles by kind.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Fds {
    /// Pseudo-terminal masters and slaves (`/dev/ptmx`, `/dev/pts/*`).
    pub pty: u64,
    pub pipe: u64,
    pub socket: u64,
    /// inotify instances (`anon_inode:inotify`).
    pub inotify: u64,
    /// GPU and display devices (`/dev/dri/*`, `/dev/nvidia*`, dma-buf).
    pub gpu: u64,
    /// eventfd, timerfd, epoll, signalfd and other anonymous inodes.
    pub anon: u64,
    /// Regular files, directories and other paths.
    pub file: u64,
}

impl Fds {
    /// Column names, in [`Fds::values`] order.
    pub const COLUMNS: [&'static str; 7] = [
        "pty_fds",
        "pipe_fds",
        "socket_fds",
        "inotify_fds",
        "gpu_fds",
        "anon_inode_fds",
        "file_fds",
    ];

    pub fn values(&self) -> [u64; 7] {
        [
            self.pty,
            self.pipe,
            self.socket,
            self.inotify,
            self.gpu,
            self.anon,
            self.file,
        ]
    }

    /// Counts one handle by the target of its `/proc/<pid>/fd/<n>` link.
    // Read from `/proc`: Linux only (the tests run everywhere).
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    pub fn add(&mut self, target: &str) {
        let slot = if target == "/dev/ptmx" || target.starts_with("/dev/pts/") {
            &mut self.pty
        } else if target.starts_with("pipe:") {
            &mut self.pipe
        } else if target.starts_with("socket:") {
            &mut self.socket
        } else if target == "anon_inode:inotify" {
            &mut self.inotify
        } else if target.starts_with("/dev/dri/")
            || target.starts_with("/dev/nvidia")
            || target.starts_with("anon_inode:dmabuf")
            || target.starts_with("/dmabuf:")
            || target.starts_with("anon_inode:sync_file")
        {
            &mut self.gpu
        } else if target.starts_with("anon_inode:") {
            &mut self.anon
        } else {
            &mut self.file
        };
        *slot += 1;
    }
}

/// What one process holds.
#[derive(Clone, Debug, Default)]
pub struct Holdings {
    pub fds: Fds,
    /// inotify watches over all its inotify instances.
    pub watches: u64,
    /// Threads by name (trailing numbers folded: `tokio-runtime-worker-3` → `tokio-runtime-worker-#`).
    pub threads: BTreeMap<String, u64>,
}

/// Reads [`Holdings`] of `pid` (Linux; `None` elsewhere or when the process is gone).
pub fn read(pid: u32) -> Option<Holdings> {
    #[cfg(target_os = "linux")]
    {
        let rd = std::fs::read_dir(format!("/proc/{pid}/fd")).ok()?;
        let mut h = Holdings::default();
        for e in rd.flatten() {
            let Ok(t) = std::fs::read_link(e.path()) else {
                continue;
            };
            let t = t.to_string_lossy();
            h.fds.add(&t);
            if t == "anon_inode:inotify" {
                let info = std::fs::read_to_string(format!(
                    "/proc/{pid}/fdinfo/{}",
                    e.file_name().to_string_lossy()
                ))
                .unwrap_or_default();
                h.watches += inotify_watches(&info);
            }
        }
        if let Ok(rd) = std::fs::read_dir(format!("/proc/{pid}/task")) {
            for e in rd.flatten() {
                let comm = std::fs::read_to_string(e.path().join("comm")).unwrap_or_default();
                *h.threads.entry(fold_name(comm.trim())).or_default() += 1;
            }
        }
        Some(h)
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = pid;
        None
    }
}

/// The watches in one inotify instance's `fdinfo` (one `inotify wd:` line each).
// Read from `/proc`: Linux only (the tests run everywhere).
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub fn inotify_watches(fdinfo: &str) -> u64 {
    fdinfo
        .lines()
        .filter(|l| l.starts_with("inotify wd:"))
        .count() as u64
}

/// A thread name with its trailing number folded, so a pool's threads count together.
// Read from `/proc`: Linux only (the tests run everywhere).
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub fn fold_name(name: &str) -> String {
    let base = name.trim_end_matches(|c: char| c.is_ascii_digit());
    if base.len() == name.len() || base.is_empty() {
        name.to_owned()
    } else {
        format!("{base}#")
    }
}

/// Descendants by kind.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Kids {
    /// Shells (terminal tabs, run configurations' wrappers).
    pub shell: u64,
    /// Expert, the language server (its BEAM and helpers).
    pub expert: u64,
    /// Other BEAMs and their helpers: test runs, the app, IEx, Mix.
    pub beam: u64,
    pub git: u64,
    pub other: u64,
}

impl Kids {
    pub const COLUMNS: [&'static str; 5] = [
        "shell_kids",
        "expert_kids",
        "beam_kids",
        "git_kids",
        "other_kids",
    ];

    pub fn values(&self) -> [u64; 5] {
        [self.shell, self.expert, self.beam, self.git, self.other]
    }

    /// Counts `kids` by their command lines.
    pub fn of(kids: &[Proc]) -> Kids {
        let mut k = Kids::default();
        for p in kids {
            match kind(&p.args) {
                Kind::Shell => k.shell += 1,
                Kind::Expert => k.expert += 1,
                Kind::Beam => k.beam += 1,
                Kind::Git => k.git += 1,
                Kind::Other => k.other += 1,
            }
        }
        k
    }
}

#[derive(Debug, PartialEq, Eq)]
enum Kind {
    Shell,
    Expert,
    Beam,
    Git,
    Other,
}

fn kind(args: &str) -> Kind {
    let exe = args.split_whitespace().next().unwrap_or("");
    let base = exe.rsplit('/').next().unwrap_or(exe);
    let lower = args.to_ascii_lowercase();
    // Expert runs as a BEAM (and its engine as another); its paths name it.
    if lower.contains("expert") {
        return Kind::Expert;
    }
    match base {
        "bash" | "sh" | "dash" | "zsh" | "fish" | "-bash" | "-sh" | "-zsh" => Kind::Shell,
        "beam.smp" | "erl_child_setup" | "inet_gethost" | "erlexec" | "erl" | "elixir" | "iex"
        | "mix" | "heart" | "epmd" => Kind::Beam,
        "git" | "git-remote-http" | "git-remote-https" => Kind::Git,
        _ if base.starts_with("git-") => Kind::Git,
        _ => Kind::Other,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn handles_are_counted_by_what_they_point_at() {
        let mut f = Fds::default();
        for t in [
            "/dev/ptmx",
            "/dev/pts/3",
            "pipe:[123]",
            "pipe:[124]",
            "socket:[9]",
            "anon_inode:inotify",
            "/dev/dri/renderD128",
            "anon_inode:[eventfd]",
            "anon_inode:[eventpoll]",
            "/home/u/project/lib/a.ex",
            "/dev/null",
        ] {
            f.add(t);
        }
        assert_eq!(
            f,
            Fds {
                pty: 2,
                pipe: 2,
                socket: 1,
                inotify: 1,
                gpu: 1,
                anon: 2,
                file: 2,
            }
        );
        assert_eq!(f.values().iter().sum::<u64>(), 11);
    }

    #[test]
    fn watches_are_the_wd_lines_of_fdinfo() {
        let info = "pos:\t0\nflags:\t02004000\nmnt_id:\t15\nino:\t1057\n\
                    inotify wd:3 ino:2a sdev:fd00001 mask:fc6 ignored_mask:0 fhandle-bytes:8 fhandle-type:1 f_handle:2a000000\n\
                    inotify wd:2 ino:29 sdev:fd00001 mask:fc6 ignored_mask:0 fhandle-bytes:8 fhandle-type:1 f_handle:29000000\n";
        assert_eq!(inotify_watches(info), 2);
        assert_eq!(inotify_watches("pos:\t0\n"), 0);
    }

    #[test]
    fn pool_threads_fold_and_children_sort_by_kind() {
        assert_eq!(fold_name("tokio-runtime-w3"), "tokio-runtime-w#");
        assert_eq!(fold_name("ide-fs-watch"), "ide-fs-watch");
        assert_eq!(fold_name("123"), "123");
        let p = |args: &str| Proc {
            pid: 1,
            ppid: 0,
            args: args.into(),
            zombie: false,
        };
        let k = Kids::of(&[
            p("/bin/bash -l"),
            p("/usr/bin/bash"),
            p("/opt/otp/erts-16/bin/beam.smp -- -root /opt/otp -- -s elixir start_cli"),
            p("/home/u/.cache/iridis/expert/bin/expert --stdio"),
            p("/opt/otp/erts-16/bin/beam.smp -- -root x -- -extra /home/u/expert/lib"),
            p("erl_child_setup 1024"),
            p("git status --porcelain"),
            p("/usr/lib/git-core/git-remote-https origin"),
            p("rg --json foo"),
        ]);
        assert_eq!(
            k,
            Kids {
                shell: 2,
                expert: 2,
                beam: 2,
                git: 2,
                other: 1,
            }
        );
    }
}
