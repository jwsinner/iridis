//! Which prebuilt OTP build fits this machine (ADR 0381).
//!
//! - **macOS** (arm64, x86_64): erlef/otp_builds, `otp-<target>.tar.gz`.
//! - **Windows** (x86_64): erlang/otp's `otp_win64_<v>.zip`.
//! - **Linux** (x86_64, aarch64, glibc): builds.hex.pm's Ubuntu builds. They link glibc,
//!   `libtinfo.so.6`, `libz.so.1`, `libstdc++.so.6` and, for `crypto`, `libcrypto.so.3`.
//!   The build is picked by the host's glibc, not its distribution name, so Debian, Fedora,
//!   Arch and Ubuntu derivatives get the newest Ubuntu build their glibc can load (measured:
//!   the ubuntu-24.04 OTP 29.2 build needs `GLIBC_2.38`, the ubuntu-22.04 one `GLIBC_2.34`).
//!   musl (Alpine) has no prebuilt build: the doctor says so and names the package manager.

use std::fmt;
use std::path::Path;

/// CPU architecture.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Arch {
    /// x86-64.
    X86_64,
    /// 64-bit ARM.
    Aarch64,
}

/// One Ubuntu build line on builds.hex.pm.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct UbuntuBuild {
    /// `24.04`.
    pub release: &'static str,
    /// Lowest glibc `(major, minor)` its binaries load on (measured, see the module docs).
    pub glibc: (u32, u32),
}

/// builds.hex.pm Ubuntu build lines, newest first. 20.04 has no OTP 29 builds; it stays as a
/// last resort for older OTP releases.
pub const UBUNTU_BUILDS: &[UbuntuBuild] = &[
    UbuntuBuild {
        release: "24.04",
        glibc: (2, 38),
    },
    UbuntuBuild {
        release: "22.04",
        glibc: (2, 34),
    },
    UbuntuBuild {
        release: "20.04",
        glibc: (2, 31),
    },
];

/// The machine, as far as choosing builds goes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Platform {
    /// Linux with glibc: candidate Ubuntu builds, newest first.
    Linux {
        /// Architecture.
        arch: Arch,
        /// The host's glibc.
        glibc: (u32, u32),
        /// Builds this glibc can load, newest first (never empty).
        builds: Vec<UbuntuBuild>,
        /// `PRETTY_NAME` from `/etc/os-release`, for messages.
        distro: String,
    },
    /// macOS.
    Macos {
        /// Architecture.
        arch: Arch,
    },
    /// Windows x64.
    Windows,
}

impl Platform {
    /// Short label: `linux-x86_64 (glibc 2.39, Ubuntu 24.04 build)`.
    pub fn label(&self) -> String {
        match self {
            Self::Linux {
                arch,
                glibc,
                builds,
                ..
            } => format!(
                "linux-{} (glibc {}.{}, Ubuntu {} build)",
                arch.as_str(),
                glibc.0,
                glibc.1,
                builds[0].release
            ),
            Self::Macos { arch } => format!("macos-{}", arch.as_str()),
            Self::Windows => "windows-x86_64".to_owned(),
        }
    }
}

impl Arch {
    /// `x86_64` / `aarch64`.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::X86_64 => "x86_64",
            Self::Aarch64 => "aarch64",
        }
    }

    /// builds.hex.pm's name: `amd64` / `arm64`.
    pub fn debian(self) -> &'static str {
        match self {
            Self::X86_64 => "amd64",
            Self::Aarch64 => "arm64",
        }
    }
}

/// Why no prebuilt toolchain fits this machine. `Display` names the way out.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PlatformError {
    /// An OS or architecture without prebuilt OTP builds.
    Unsupported(String),
    /// Linux with musl libc (Alpine).
    Musl,
    /// glibc older than every build.
    GlibcTooOld {
        /// Host glibc.
        found: (u32, u32),
    },
    /// The glibc version could not be determined.
    UnknownLibc,
}

impl fmt::Display for PlatformError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unsupported(p) => write!(
                f,
                "No prebuilt Erlang/OTP is published for {p}. Install Erlang and Elixir with \
                 your package manager or a version manager (mise, asdf), then reopen the project."
            ),
            Self::Musl => f.write_str(
                "Prebuilt Erlang/OTP builds need glibc; this system uses musl (Alpine). \
                 Install them with `apk add erlang elixir`, or use a glibc-based system.",
            ),
            Self::GlibcTooOld { found } => write!(
                f,
                "This system's glibc {}.{} is older than any prebuilt Erlang/OTP build \
                 (2.31 or newer). Install Erlang and Elixir with your package manager.",
                found.0, found.1
            ),
            Self::UnknownLibc => f.write_str(
                "Could not determine this system's C library, so no prebuilt Erlang/OTP \
                 build can be chosen. Install Erlang and Elixir with your package manager.",
            ),
        }
    }
}

impl std::error::Error for PlatformError {}

/// The platform this process runs on.
pub fn current() -> Result<Platform, PlatformError> {
    let arch = match std::env::consts::ARCH {
        "x86_64" => Arch::X86_64,
        "aarch64" => Arch::Aarch64,
        other => {
            return Err(PlatformError::Unsupported(format!(
                "{}-{other}",
                std::env::consts::OS
            )));
        }
    };
    match std::env::consts::OS {
        "macos" => Ok(Platform::Macos { arch }),
        "windows" if arch == Arch::X86_64 => Ok(Platform::Windows),
        "linux" => {
            let os_release = std::fs::read_to_string("/etc/os-release").unwrap_or_default();
            linux(arch, host_libc(), &os_release)
        }
        os => Err(PlatformError::Unsupported(format!(
            "{os}-{}",
            arch.as_str()
        ))),
    }
}

/// The host's C library on Linux.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Libc {
    /// glibc `(major, minor)`.
    Glibc(u32, u32),
    /// musl.
    Musl,
    /// Unknown.
    Unknown,
}

/// Chooses the Linux builds for `libc` (pure; see the module docs).
pub fn linux(arch: Arch, libc: Libc, os_release: &str) -> Result<Platform, PlatformError> {
    let glibc = match libc {
        Libc::Glibc(a, b) => (a, b),
        Libc::Musl => return Err(PlatformError::Musl),
        Libc::Unknown => return Err(PlatformError::UnknownLibc),
    };
    let builds: Vec<UbuntuBuild> = UBUNTU_BUILDS
        .iter()
        .filter(|b| b.glibc <= glibc)
        .copied()
        .collect();
    if builds.is_empty() {
        return Err(PlatformError::GlibcTooOld { found: glibc });
    }
    let distro = os_release_field(os_release, "PRETTY_NAME")
        .or_else(|| os_release_field(os_release, "ID"))
        .unwrap_or_else(|| "Linux".to_owned());
    Ok(Platform::Linux {
        arch,
        glibc,
        builds,
        distro,
    })
}

/// A field of `/etc/os-release`, unquoted.
pub fn os_release_field(text: &str, key: &str) -> Option<String> {
    text.lines().find_map(|l| {
        let v = l.strip_prefix(key)?.strip_prefix('=')?;
        Some(v.trim().trim_matches('"').trim_matches('\'').to_owned())
    })
}

#[cfg(all(target_os = "linux", target_env = "gnu"))]
fn host_libc() -> Libc {
    // SAFETY: gnu_get_libc_version returns a pointer to a static NUL-terminated string.
    let v = unsafe { std::ffi::CStr::from_ptr(libc::gnu_get_libc_version()) };
    parse_glibc(&v.to_string_lossy())
}

#[cfg(all(target_os = "linux", not(target_env = "gnu")))]
fn host_libc() -> Libc {
    // A musl-linked Iridis, or glibc that this binary cannot ask: look for the loaders.
    if Path::new("/lib/ld-musl-x86_64.so.1").exists()
        || Path::new("/lib/ld-musl-aarch64.so.1").exists()
    {
        Libc::Musl
    } else {
        Libc::Unknown
    }
}

#[cfg(not(target_os = "linux"))]
fn host_libc() -> Libc {
    Libc::Unknown
}

/// Parses `2.39` (and `2.39.1`).
pub fn parse_glibc(s: &str) -> Libc {
    let mut it = s.trim().split('.');
    match (
        it.next().and_then(|x| x.parse().ok()),
        it.next().and_then(|x| x.parse().ok()),
    ) {
        (Some(a), Some(b)) => Libc::Glibc(a, b),
        _ => Libc::Unknown,
    }
}

/// Shared libraries the Linux builds need, with a package hint per distribution family.
pub const LINUX_LIBS: &[(&str, &str)] = &[
    (
        "libtinfo.so.6",
        "libtinfo6 (Debian/Ubuntu), ncurses-libs (Fedora), ncurses (Arch)",
    ),
    (
        "libcrypto.so.3",
        "libssl3 (Debian/Ubuntu), openssl-libs (Fedora), openssl (Arch)",
    ),
    ("libz.so.1", "zlib1g (Debian/Ubuntu), zlib (Fedora/Arch)"),
    (
        "libstdc++.so.6",
        "libstdc++6 (Debian/Ubuntu), libstdc++ (Fedora), gcc-libs (Arch)",
    ),
];

/// Library directories searched for [`LINUX_LIBS`].
const LIB_DIRS: &[&str] = &[
    "/lib",
    "/lib64",
    "/usr/lib",
    "/usr/lib64",
    "/lib/x86_64-linux-gnu",
    "/usr/lib/x86_64-linux-gnu",
    "/lib/aarch64-linux-gnu",
    "/usr/lib/aarch64-linux-gnu",
];

/// [`LINUX_LIBS`] entries not found in the usual library directories (a few `stat`s).
/// Advisory: the post-install check is the real test.
pub fn missing_linux_libs(root: &Path) -> Vec<(&'static str, &'static str)> {
    LINUX_LIBS
        .iter()
        .filter(|(lib, _)| {
            !LIB_DIRS
                .iter()
                .any(|d| root.join(d.trim_start_matches('/')).join(lib).exists())
        })
        .copied()
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const DEBIAN: &str = "PRETTY_NAME=\"Debian GNU/Linux 12 (bookworm)\"\nID=debian\n";

    #[test]
    fn picks_by_glibc() {
        let p = linux(Arch::X86_64, Libc::Glibc(2, 39), "ID=ubuntu\n").unwrap();
        let Platform::Linux { builds, .. } = &p else {
            panic!()
        };
        assert_eq!(builds[0].release, "24.04");
        assert_eq!(builds.len(), 3);
        // Debian 12 has glibc 2.36: the 22.04 build.
        let p = linux(Arch::Aarch64, Libc::Glibc(2, 36), DEBIAN).unwrap();
        let Platform::Linux { builds, distro, .. } = &p else {
            panic!()
        };
        assert_eq!(builds[0].release, "22.04");
        assert_eq!(distro, "Debian GNU/Linux 12 (bookworm)");
        assert!(p.label().contains("Ubuntu 22.04 build"), "{}", p.label());
        assert_eq!(
            linux(Arch::X86_64, Libc::Glibc(2, 28), DEBIAN),
            Err(PlatformError::GlibcTooOld { found: (2, 28) })
        );
        assert_eq!(
            linux(Arch::X86_64, Libc::Musl, ""),
            Err(PlatformError::Musl)
        );
        assert!(PlatformError::Musl.to_string().contains("apk add"));
    }

    #[test]
    fn glibc_strings() {
        assert_eq!(parse_glibc("2.39"), Libc::Glibc(2, 39));
        assert_eq!(parse_glibc("2.35.1\n"), Libc::Glibc(2, 35));
        assert_eq!(parse_glibc("musl"), Libc::Unknown);
    }

    #[test]
    fn missing_libs_in_a_fake_root() {
        let d = std::env::temp_dir().join(format!("ide-toolchain-libs-{}", std::process::id()));
        let lib = d.join("usr/lib/x86_64-linux-gnu");
        std::fs::create_dir_all(&lib).unwrap();
        for l in ["libtinfo.so.6", "libz.so.1", "libstdc++.so.6"] {
            std::fs::write(lib.join(l), b"").unwrap();
        }
        let missing = missing_linux_libs(&d);
        assert_eq!(missing.len(), 1);
        assert_eq!(missing[0].0, "libcrypto.so.3");
        let _ = std::fs::remove_dir_all(&d);
    }
}
