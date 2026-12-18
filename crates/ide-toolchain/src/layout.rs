//! Where toolchains are installed and how existing installs are found (ADR 0382).
//!
//! The layout is the official installer's (`install.sh` / `install.bat`), so a toolchain
//! installed by Iridis is the same one a terminal user gets from elixir-lang.org's
//! instructions, and one installed by those scripts is found and used by Iridis:
//!
//! ```text
//! ~/.elixir-install/                     (%USERPROFILE%\.elixir-install on Windows)
//!   installs/otp/29.2/                   bin/erl
//!   installs/elixir/1.20.5-otp-29/       bin/elixir, bin/mix, bin/iex
//!   tmp/                                 downloads and staging (Iridis: *.part, *.staging)
//! ```
//!
//! Iridis writes `.iridis-install.json` into each directory it installs (source URL,
//! SHA-256 and how it was verified). A directory without it came from the official scripts
//! (or the user) and is never modified or removed by Iridis.
//!
//! Discovery reads two directories and `stat`s one executable per entry; it runs nothing.

use std::path::{Path, PathBuf};

use ide_mix::{ElixirVersion, HostEnv};
use serde::{Deserialize, Serialize};

use crate::catalog::Tool;
use crate::select::cmp_otp;

/// Overrides the install root (tests, perf runs, users who want another location).
pub const ENV_ROOT: &str = "IRIDIS_TOOLCHAIN_ROOT";

/// The marker file Iridis writes into each install.
pub const MARKER: &str = ".iridis-install.json";

/// The install root and its subdirectories.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Layout {
    /// `~/.elixir-install` (or [`ENV_ROOT`]).
    pub root: PathBuf,
}

impl Layout {
    /// A layout at `root`.
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    /// [`ENV_ROOT`], else `<home>/.elixir-install`; `None` without a home directory.
    pub fn from_env(env: &HostEnv) -> Option<Self> {
        if let Some(r) = env.abs_path(ENV_ROOT) {
            return Some(Self::new(r));
        }
        let home = env
            .home()
            .or_else(|| cfg!(windows).then(|| env.abs_path("USERPROFILE")).flatten())?;
        Some(Self::new(home.join(".elixir-install")))
    }

    /// `installs/otp/<version>`.
    pub fn otp_dir(&self, version: &str) -> PathBuf {
        self.root.join("installs").join("otp").join(version)
    }

    /// `installs/elixir/<version>-otp-<otp>`.
    pub fn elixir_dir(&self, version: &ElixirVersion, otp: u32) -> PathBuf {
        self.root
            .join("installs")
            .join("elixir")
            .join(format!("{version}-otp-{otp}"))
    }

    /// `tmp/`.
    pub fn tmp_dir(&self) -> PathBuf {
        self.root.join("tmp")
    }

    /// Finds the installs under the root (files only).
    pub fn discover(&self) -> Installs {
        let mut out = Installs::default();
        for (tool, sub) in [(Tool::Otp, "otp"), (Tool::Elixir, "elixir")] {
            let dir = self.root.join("installs").join(sub);
            let Ok(rd) = std::fs::read_dir(&dir) else {
                continue;
            };
            for e in rd.flatten() {
                let path = e.path();
                let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
                    continue;
                };
                if name.starts_with('.') {
                    continue;
                }
                let marker = read_marker(&path);
                let complete = executable(&path, tool).is_file()
                    && marker
                        .as_ref()
                        .is_none_or(|m| m.state == MarkerState::Complete);
                if !complete {
                    out.incomplete.push(path);
                    continue;
                }
                let found = match tool {
                    Tool::Otp => Installed {
                        tool,
                        version: name.to_owned(),
                        elixir_otp: None,
                        dir: path,
                        by_iridis: marker.is_some(),
                    },
                    Tool::Elixir => {
                        let Some((v, otp)) = name.rsplit_once("-otp-") else {
                            continue;
                        };
                        let (Some(_), Ok(otp)) = (ElixirVersion::parse(v), otp.parse()) else {
                            continue;
                        };
                        Installed {
                            tool,
                            version: v.to_owned(),
                            elixir_otp: Some(otp),
                            dir: path,
                            by_iridis: marker.is_some(),
                        }
                    }
                };
                match tool {
                    Tool::Otp => out.otp.push(found),
                    Tool::Elixir => out.elixir.push(found),
                }
            }
        }
        out.otp.sort_by(|a, b| cmp_otp(&b.version, &a.version));
        out.elixir.sort_by(|a, b| {
            let v = |i: &Installed| ElixirVersion::parse(&i.version);
            v(b).cmp(&v(a)).then(b.elixir_otp.cmp(&a.elixir_otp))
        });
        out
    }
}

/// The main executable of an install: `bin/erl` / `bin/elixir` (`.exe` / `.bat` on Windows).
pub fn executable(dir: &Path, tool: Tool) -> PathBuf {
    let bin = dir.join("bin");
    match (tool, cfg!(windows)) {
        (Tool::Otp, false) => bin.join("erl"),
        (Tool::Otp, true) => bin.join("erl.exe"),
        (Tool::Elixir, false) => bin.join("elixir"),
        (Tool::Elixir, true) => bin.join("elixir.bat"),
    }
}

/// One install found under the root.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Installed {
    /// Which tool.
    pub tool: Tool,
    /// OTP full version or Elixir version, from the directory name.
    pub version: String,
    /// For Elixir: the OTP major of the build.
    pub elixir_otp: Option<u32>,
    /// The install directory.
    pub dir: PathBuf,
    /// True if Iridis installed it (marker present).
    pub by_iridis: bool,
}

impl Installed {
    /// `<dir>/bin`.
    pub fn bin(&self) -> PathBuf {
        self.dir.join("bin")
    }
}

/// What is installed under a [`Layout`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Installs {
    /// OTP installs, newest first.
    pub otp: Vec<Installed>,
    /// Elixir installs, newest first.
    pub elixir: Vec<Installed>,
    /// Directories without their executable or with an unfinished Iridis marker.
    pub incomplete: Vec<PathBuf>,
}

impl Installs {
    /// True if nothing usable is installed.
    pub fn is_empty(&self) -> bool {
        self.otp.is_empty() || self.elixir.is_empty()
    }

    /// The OTP install of exactly `version`.
    pub fn otp(&self, version: &str) -> Option<&Installed> {
        self.otp.iter().find(|i| i.version == version)
    }

    /// The Elixir install of exactly `version` built for `otp`.
    pub fn elixir(&self, version: &ElixirVersion, otp: u32) -> Option<&Installed> {
        let v = version.to_string();
        self.elixir
            .iter()
            .find(|i| i.version == v && i.elixir_otp == Some(otp))
    }
}

/// State recorded in [`MARKER`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MarkerState {
    /// Extracted and configured, not yet checked (an interrupted install stops here).
    Staged,
    /// Checked and in use.
    Complete,
}

/// How a download was verified.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "by", rename_all = "snake_case")]
pub enum VerifiedBy {
    /// Against a digest shipped with Iridis.
    Pinned,
    /// Against the publisher's checksum list at `url`.
    PublisherList {
        /// The list.
        url: String,
    },
    /// Against GitHub's asset digest from the release API.
    GithubDigest {
        /// The API URL.
        url: String,
    },
    /// Against the `.sha256sum` next to the asset.
    Sidecar {
        /// The sidecar.
        url: String,
    },
}

impl std::fmt::Display for VerifiedBy {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Pinned => f.write_str("SHA-256 pinned in Iridis"),
            Self::PublisherList { url } => write!(f, "SHA-256 from the publisher's list {url}"),
            Self::GithubDigest { url } => write!(f, "SHA-256 from GitHub's release record {url}"),
            Self::Sidecar { url } => write!(f, "SHA-256 from {url}"),
        }
    }
}

/// The content of [`MARKER`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Marker {
    /// Format version (1).
    pub format: u32,
    /// `otp` or `elixir`.
    pub tool: String,
    /// Version.
    pub version: String,
    /// Where it was downloaded from.
    pub url: String,
    /// SHA-256 of the archive.
    pub sha256: String,
    /// How the digest was trusted.
    pub verified: VerifiedBy,
    /// Seconds since the Unix epoch.
    pub installed_at: u64,
    /// See [`MarkerState`].
    pub state: MarkerState,
}

/// Reads `<dir>/.iridis-install.json`.
pub fn read_marker(dir: &Path) -> Option<Marker> {
    let text = std::fs::read_to_string(dir.join(MARKER)).ok()?;
    serde_json::from_str(&text).ok()
}

/// Writes `<dir>/.iridis-install.json`.
pub fn write_marker(dir: &Path, m: &Marker) -> std::io::Result<()> {
    let text = serde_json::to_string_pretty(m).map_err(std::io::Error::other)?;
    std::fs::write(dir.join(MARKER), text)
}

#[cfg(test)]
mod tests {
    use super::*;

    pub(crate) fn fake_install(dir: &Path, tool: Tool) {
        let exe = executable(dir, tool);
        std::fs::create_dir_all(exe.parent().unwrap()).unwrap();
        std::fs::write(&exe, b"#!/bin/sh\n").unwrap();
    }

    #[test]
    fn root_from_env() {
        let env = HostEnv::from_vars([("HOME", "/home/u")]);
        assert_eq!(
            Layout::from_env(&env).unwrap().root,
            PathBuf::from("/home/u/.elixir-install")
        );
        let env = HostEnv::from_vars([("HOME", "/home/u"), (ENV_ROOT, "/opt/tc")]);
        assert_eq!(
            Layout::from_env(&env).unwrap().root,
            PathBuf::from("/opt/tc")
        );
        assert_eq!(
            Layout::from_env(&HostEnv::from_vars::<_, &str, &str>([])),
            None
        );
        let l = Layout::new("/r");
        assert_eq!(l.otp_dir("29.2"), PathBuf::from("/r/installs/otp/29.2"));
        assert_eq!(
            l.elixir_dir(&ElixirVersion::parse("1.20.5").unwrap(), 29),
            PathBuf::from("/r/installs/elixir/1.20.5-otp-29")
        );
    }

    #[test]
    fn discovers_official_and_iridis_installs() {
        let d = std::env::temp_dir().join(format!("ide-toolchain-layout-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let l = Layout::new(&d);
        fake_install(&l.otp_dir("28.5.0.10"), Tool::Otp);
        fake_install(&l.otp_dir("29.2"), Tool::Otp);
        let ex = ElixirVersion::parse("1.20.5").unwrap();
        fake_install(&l.elixir_dir(&ex, 29), Tool::Elixir);
        fake_install(&l.elixir_dir(&ex, 28), Tool::Elixir);
        // An Iridis install interrupted before its check.
        let staged = l.otp_dir("27.3.4.21");
        fake_install(&staged, Tool::Otp);
        let m = Marker {
            format: 1,
            tool: "otp".into(),
            version: "27.3.4.21".into(),
            url: "u".into(),
            sha256: "s".into(),
            verified: VerifiedBy::Pinned,
            installed_at: 0,
            state: MarkerState::Staged,
        };
        write_marker(&staged, &m).unwrap();
        // A completed Iridis install.
        write_marker(
            &l.otp_dir("29.2"),
            &Marker {
                state: MarkerState::Complete,
                version: "29.2".into(),
                ..m
            },
        )
        .unwrap();
        // Junk.
        std::fs::create_dir_all(d.join("installs/elixir/garbage")).unwrap();
        let i = l.discover();
        assert_eq!(
            i.otp.iter().map(|x| x.version.as_str()).collect::<Vec<_>>(),
            vec!["29.2", "28.5.0.10"]
        );
        assert!(i.otp[0].by_iridis && !i.otp[1].by_iridis);
        assert_eq!(i.elixir.len(), 2);
        assert_eq!(i.elixir[0].elixir_otp, Some(29));
        assert!(i.elixir(&ex, 28).is_some());
        assert!(i.incomplete.contains(&staged));
        assert_eq!(
            read_marker(&l.otp_dir("29.2")).unwrap().state,
            MarkerState::Complete
        );
        let _ = std::fs::remove_dir_all(&d);
    }
}
