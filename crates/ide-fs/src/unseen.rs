//! Whether programs Iridis cannot see may be using a folder (ADR 1185).
//!
//! Some decisions rest on "no other program is running": the stale `index.lock` check
//! (ADR 1124) scans the process table for a `git`. That scan only sees this machine's (or
//! this sandbox's) processes. A git on another machine (a network drive), in WSL while Iridis
//! runs on Windows, on Windows while Iridis runs in WSL, on the host of a VirtualBox shared
//! folder, in a container's VM (Docker Desktop on macOS and Windows), or outside the sandbox
//! Iridis itself runs in (Flatpak, a container) is invisible to it.
//!
//! [`unseen_processes`] says when that may be the case for a path, and why, in words for a
//! message. It is a cheap check (a `statfs` and a few file tests), meant for rare actions.

use std::path::Path;

/// Why a program Iridis cannot see may be using files at `path` (see the module docs), or
/// `None` when every process that could is on this machine's process table.
pub fn unseen_processes(path: &Path) -> Option<String> {
    if let Some(why) = sandbox() {
        return Some(why.to_owned());
    }
    if let Some(why) = remote(path) {
        return Some(why);
    }
    dev_container(path).map(str::to_owned)
}

/// Iridis itself runs where it cannot see the machine's other processes.
#[cfg(target_os = "linux")]
fn sandbox() -> Option<&'static str> {
    sandbox_from(&Host)
}

#[cfg(not(target_os = "linux"))]
fn sandbox() -> Option<&'static str> {
    None
}

/// What [`sandbox_from`] looks at: files, their first bytes, environment variables.
#[cfg(target_os = "linux")]
trait Probe {
    fn exists(&self, path: &str) -> bool;
    fn var(&self, name: &str) -> Option<std::ffi::OsString>;
    /// The start of a small file (`/proc`), or `None` if unreadable.
    fn head(&self, path: &str) -> Option<Vec<u8>>;
}

/// This machine.
#[cfg(target_os = "linux")]
struct Host;

#[cfg(target_os = "linux")]
impl Probe for Host {
    fn exists(&self, path: &str) -> bool {
        Path::new(path).exists()
    }
    fn var(&self, name: &str) -> Option<std::ffi::OsString> {
        std::env::var_os(name)
    }
    fn head(&self, path: &str) -> Option<Vec<u8>> {
        use std::io::Read as _;
        let mut b = Vec::new();
        std::fs::File::open(path)
            .ok()?
            .take(256)
            .read_to_end(&mut b)
            .ok()?;
        Some(b)
    }
}

#[cfg(target_os = "linux")]
fn sandbox_from(p: &dyn Probe) -> Option<&'static str> {
    if p.exists("/.flatpak-info") {
        return Some("Iridis runs in a Flatpak sandbox, which cannot see programs outside it");
    }
    if p.exists("/.dockerenv") || p.exists("/run/.containerenv") {
        return Some("Iridis runs in a container, which cannot see programs outside it");
    }
    if wsl(p) {
        return Some(
            "Iridis runs in WSL, where programs on Windows can use the repository and Iridis cannot see them",
        );
    }
    None
}

/// WSL 1 or 2: Windows programs reach every file (a work tree on ext4 through `\\wsl$`,
/// one on a Windows drive directly), and `git.exe` there is not on this process table. The
/// variable WSL sets, its interop handler (gone when interop is off), or its kernel's name
/// (`…-Microsoft` in WSL 1, `…-microsoft-standard-WSL2` in WSL 2).
#[cfg(target_os = "linux")]
fn wsl(p: &dyn Probe) -> bool {
    p.var("WSL_DISTRO_NAME").is_some_and(|v| !v.is_empty())
        || p.exists("/proc/sys/fs/binfmt_misc/WSLInterop")
        || p.exists("/proc/sys/fs/binfmt_misc/WSLInterop-late")
        || p.head("/proc/sys/kernel/osrelease")
            .is_some_and(|b| b.windows(9).any(|w| w.eq_ignore_ascii_case(b"microsoft")))
}

/// The Linux file system types whose files other machines (or another OS) can change:
/// NFS, SMB/CIFS (three magics), FUSE (sshfs, rclone, virtiofs), 9P (WSL's Windows drives,
/// VM shares), VirtualBox shared folders (`vboxsf`), Ceph, AFS, Coda, OCFS2, GFS2 and
/// Lustre. WSL 1's `drvfs` needs no entry: Iridis in WSL is reported as such.
#[cfg(any(target_os = "linux", target_os = "android"))]
const SHARED_FS: &[(u64, &str)] = &[
    (0x6969, "NFS"),
    (0x517B, "SMB"),
    (0xFF53_4D42, "SMB"),
    (0xFE53_4D42, "SMB"),
    (0x6573_5546, "FUSE"),
    (0x0102_1997, "9P"),
    (0x786F_4256, "VirtualBox shared folder"),
    (0x00C3_6400, "Ceph"),
    (0x5346_414F, "AFS"),
    (0x7375_7245, "Coda"),
    (0x7461_636F, "OCFS2"),
    (0x0116_1970, "GFS2"),
    (0x0BD0_0BD0, "Lustre"),
];

#[cfg(any(target_os = "linux", target_os = "android"))]
fn remote(path: &Path) -> Option<String> {
    let st = rustix::fs::statfs(path).ok()?;
    #[allow(clippy::unnecessary_cast, clippy::useless_conversion)] // its type varies by target
    let kind = st.f_type as u64;
    shared_kind(kind).map(shared_drive)
}

/// The name of a shared file system type (`statfs`'s `f_type`), if it is one.
#[cfg(any(target_os = "linux", target_os = "android"))]
fn shared_kind(f_type: u64) -> Option<&'static str> {
    // f_type is signed on some targets: compare the low 32 bits as the kernel sets them.
    let kind = f_type & 0xFFFF_FFFF;
    SHARED_FS
        .iter()
        .find(|(m, _)| *m == kind)
        .map(|(_, name)| *name)
}

/// "the repository is on a shared drive (NFS), …" (built without `format!`: a hot crate).
#[cfg(unix)]
fn shared_drive(kind: &str) -> String {
    let mut s = String::from("the repository is on a shared drive (");
    s.push_str(kind);
    s.push_str("), where a program on another machine can use it");
    s
}

#[cfg(target_os = "macos")]
fn remote(path: &Path) -> Option<String> {
    let st = rustix::fs::statfs(path).ok()?;
    let name: Vec<u8> = st
        .f_fstypename
        .iter()
        .take_while(|c| **c != 0)
        .map(|c| *c as u8)
        .collect();
    let name = String::from_utf8_lossy(&name).into_owned();
    matches!(
        name.as_str(),
        "nfs" | "smbfs" | "afpfs" | "webdav" | "cifs" | "macfuse" | "osxfuse" | "fusefs"
    )
    .then(|| shared_drive(&name))
}

#[cfg(windows)]
fn remote(path: &Path) -> Option<String> {
    let mut s = path.as_os_str().to_string_lossy().to_ascii_lowercase();
    if let Some(rest) = s.strip_prefix(r"\\?\unc\") {
        let mut unc = String::from(r"\\");
        unc.push_str(rest);
        s = unc;
    }
    if s.starts_with(r"\\wsl$\") || s.starts_with(r"\\wsl.localhost\") {
        return Some(
            "the repository is in WSL, where Iridis cannot see the programs running".into(),
        );
    }
    if s.starts_with(r"\\") {
        return Some(
            "the repository is on a network share, where a program on another machine can use it"
                .into(),
        );
    }
    crate::delete::is_remote_drive(path).then(|| {
        "the repository is on a network drive, where a program on another machine can use it".into()
    })
}

#[cfg(not(any(unix, windows)))]
fn remote(_: &Path) -> Option<String> {
    None
}

#[cfg(all(
    unix,
    not(any(target_os = "linux", target_os = "android", target_os = "macos"))
))]
fn remote(_: &Path) -> Option<String> {
    None
}

/// macOS and Windows run Docker's containers in a VM: a dev container's git is not on the
/// host's process table. `path` is a git folder or a file in the work tree.
fn dev_container(path: &Path) -> Option<&'static str> {
    if !cfg!(any(target_os = "macos", windows)) {
        return None;
    }
    let found = path
        .ancestors()
        .take(4)
        .any(|d| d.join(".devcontainer").is_dir() || d.join(".devcontainer.json").is_file());
    found.then_some("the project has a dev container, whose programs run in a VM Iridis cannot see")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A local folder on this machine (outside a sandbox) is seen: nothing to report. In the
    /// run container the sandbox reason is given instead.
    #[test]
    fn local_folders_are_seen() {
        let d = std::env::temp_dir();
        let got = unseen_processes(&d);
        match sandbox() {
            Some(why) => assert_eq!(got.as_deref(), Some(why)),
            None => assert_eq!(remote(&d), None, "{}", d.display()),
        }
    }

    /// Inputs for [`sandbox_from`]: the files that exist, the variables set, `/proc` text.
    #[cfg(target_os = "linux")]
    #[derive(Default)]
    struct Fake {
        files: Vec<&'static str>,
        vars: Vec<(&'static str, &'static str)>,
        heads: Vec<(&'static str, &'static str)>,
    }

    #[cfg(target_os = "linux")]
    impl Probe for Fake {
        fn exists(&self, path: &str) -> bool {
            self.files.contains(&path)
        }
        fn var(&self, name: &str) -> Option<std::ffi::OsString> {
            self.vars.iter().find(|v| v.0 == name).map(|v| v.1.into())
        }
        fn head(&self, path: &str) -> Option<Vec<u8>> {
            self.heads
                .iter()
                .find(|h| h.0 == path)
                .map(|h| h.1.as_bytes().to_vec())
        }
    }

    /// Hardening S (finding 5, ADR 1202): Iridis in WSL (1 or 2) can be sharing the
    /// repository with Windows programs (`git.exe` through `\\wsl$`, or on the Windows
    /// drives), which the process table does not show. On main none of these was detected.
    #[cfg(target_os = "linux")]
    #[test]
    fn wsl_is_a_place_with_unseen_programs() {
        let plain = Fake {
            heads: vec![("/proc/sys/kernel/osrelease", "6.8.0-142-generic\n")],
            ..Fake::default()
        };
        assert_eq!(sandbox_from(&plain), None);
        let wsl2_env = Fake {
            vars: vec![("WSL_DISTRO_NAME", "Ubuntu")],
            ..Fake::default()
        };
        let interop = Fake {
            files: vec!["/proc/sys/fs/binfmt_misc/WSLInterop"],
            ..Fake::default()
        };
        let interop_late = Fake {
            files: vec!["/proc/sys/fs/binfmt_misc/WSLInterop-late"],
            ..Fake::default()
        };
        // WSL 1 (drvfs, its own kernel string) and WSL 2, with the variables stripped (sudo,
        // a systemd unit) and interop turned off.
        let wsl1 = Fake {
            heads: vec![("/proc/sys/kernel/osrelease", "4.4.0-19041-Microsoft\n")],
            ..Fake::default()
        };
        let wsl2 = Fake {
            heads: vec![(
                "/proc/sys/kernel/osrelease",
                "5.15.167.4-microsoft-standard-WSL2\n",
            )],
            ..Fake::default()
        };
        for (what, f) in [
            ("WSL_DISTRO_NAME", &wsl2_env),
            ("WSLInterop", &interop),
            ("WSLInterop-late", &interop_late),
            ("WSL 1 kernel", &wsl1),
            ("WSL 2 kernel", &wsl2),
        ] {
            let why = sandbox_from(f).unwrap_or_else(|| panic!("{what}: not detected"));
            assert!(
                why.contains("WSL") && why.contains("Windows"),
                "{what}: {why}"
            );
        }
        // An empty variable is not WSL.
        let empty = Fake {
            vars: vec![("WSL_DISTRO_NAME", "")],
            ..Fake::default()
        };
        assert_eq!(sandbox_from(&empty), None);
    }

    /// VirtualBox shared folders (`vboxsf`, magic 0x786F4256): the host's programs use
    /// them. Missing on main.
    #[cfg(any(target_os = "linux", target_os = "android"))]
    #[test]
    fn virtualbox_shared_folders_are_shared() {
        let got = shared_kind(0x786F_4256).expect("vboxsf");
        assert!(got.contains("VirtualBox"), "{got}");
        // Sign-extended as some targets report f_type.
        assert_eq!(shared_kind(0xFFFF_FFFF_FF53_4D42), Some("SMB"));
        assert_eq!(shared_kind(0xEF53), None);
    }

    #[cfg(any(target_os = "linux", target_os = "android"))]
    #[test]
    fn shared_file_systems_are_known() {
        let names: Vec<&str> = SHARED_FS.iter().map(|(_, n)| *n).collect();
        for want in ["NFS", "SMB", "FUSE", "9P"] {
            assert!(names.contains(&want), "{want}");
        }
        // ext4 and tmpfs are local.
        for local in [0xEF53u64, 0x0102_1994] {
            assert!(!SHARED_FS.iter().any(|(m, _)| *m == local));
        }
    }
}
