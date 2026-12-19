//! What the generators need, read from files (ADR 0483): the Mix archives directory and
//! the archives in it (Hex, `phx_new`, `igniter_new`), and the local Rebar3 Mix installs
//! for dependencies built with Rebar. Nothing is spawned; a scan is a directory listing.
//!
//! The commands that install them are shown to the user and run only after a click
//! (`mix archive.install hex phx_new 1.8.19 --force`, `mix local.hex --force`,
//! `mix local.rebar --force`). `--force` skips Mix's own "Are you sure?" prompt: the click
//! is the confirmation, and the generators run without a terminal.

use std::collections::BTreeSet;
use std::ffi::OsString;
use std::path::{Path, PathBuf};

use super::spec::{ArchiveName, MixCommand};
use crate::env::HostEnv;
use crate::toolchain::Toolchain;

/// Where Mix keeps per-user state for a toolchain, as `Mix.Utils.mix_home/0` and
/// `Mix.path_for(:archives)` compute it: `MIX_HOME`, else `$XDG_DATA_HOME/mix` when
/// `MIX_XDG` is set, else `~/.mix`; archives in `MIX_ARCHIVES` or `<mix home>/archives`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MixPaths {
    /// Mix's home.
    pub home: PathBuf,
    /// The archives directory.
    pub archives: PathBuf,
}

impl MixPaths {
    /// For `tc` (its environment changes, e.g. mise's `MIX_HOME`, win over `env`).
    pub fn for_toolchain(tc: &Toolchain, env: &HostEnv) -> Option<Self> {
        let lookup = |name: &str| -> Option<OsString> {
            tc.env
                .iter()
                .rev()
                .find(|(k, _)| k.as_os_str() == std::ffi::OsStr::new(name))
                .map(|(_, v)| v.clone())
                .or_else(|| env.var(name).map(OsString::from))
                .filter(|v| !v.is_empty())
        };
        Self::from_lookup(lookup, env.home())
    }

    /// From a variable lookup and the home directory.
    pub fn from_lookup(
        lookup: impl Fn(&str) -> Option<OsString>,
        home: Option<PathBuf>,
    ) -> Option<Self> {
        let mix_home = match lookup("MIX_HOME") {
            Some(h) => PathBuf::from(h),
            None if lookup("MIX_XDG").is_some_and(|v| v == "1" || v == "true") => {
                match lookup("XDG_DATA_HOME") {
                    Some(d) => PathBuf::from(d).join("mix"),
                    None => home.clone()?.join(".local/share/mix"),
                }
            }
            None => home?.join(".mix"),
        };
        let archives = lookup("MIX_ARCHIVES")
            .map(PathBuf::from)
            .unwrap_or_else(|| mix_home.join("archives"));
        Some(Self {
            home: mix_home,
            archives,
        })
    }

    /// Where `mix local.rebar` puts `rebar3` for Elixir `major.minor` on OTP `otp`
    /// (`Mix.Rebar.local_rebar_path/1`).
    pub fn local_rebar(&self, elixir: (u32, u32), otp: u32) -> PathBuf {
        self.home
            .join("elixir")
            .join(format!("{}-{}-otp-{otp}", elixir.0, elixir.1))
            .join("rebar3")
    }
}

/// An installed archive.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Archive {
    /// `hex`, `phx_new`, …
    pub name: String,
    /// Its version.
    pub version: String,
    /// The directory (or `.ez` of older Mix versions).
    pub path: PathBuf,
}

/// The archives found in a directory.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Archives {
    /// Every archive, sorted by name then version.
    pub all: Vec<Archive>,
}

impl Archives {
    /// Lists `dir` (missing: none installed). Mix installs `<name>-<version>/` (Elixir
    /// 1.9+) or `<name>-<version>.ez`.
    pub fn scan(dir: &Path) -> Self {
        let mut all = Vec::new();
        if let Ok(rd) = std::fs::read_dir(dir) {
            for e in rd.flatten() {
                let file = e.file_name();
                let Some(s) = file.to_str() else { continue };
                let stem = s.strip_suffix(".ez").unwrap_or(s);
                let Some((name, version)) = split_name_version(stem) else {
                    continue;
                };
                all.push(Archive {
                    name: name.to_owned(),
                    version: version.to_owned(),
                    path: e.path(),
                });
            }
        }
        all.sort_by(|a, b| {
            a.name
                .cmp(&b.name)
                .then_with(|| version_key(&a.version).cmp(&version_key(&b.version)))
        });
        Self { all }
    }

    /// The newest installed version of `name`.
    pub fn get(&self, name: &str) -> Option<&Archive> {
        self.all.iter().rev().find(|a| a.name == name)
    }

    /// The newest installed `archive`.
    pub fn generator(&self, archive: ArchiveName) -> Option<&Archive> {
        self.get(archive.package())
    }

    /// Hex is installed.
    pub fn has_hex(&self) -> bool {
        self.get("hex").is_some()
    }
}

/// `phx_new-1.8.19` → (`phx_new`, `1.8.19`): the version starts after the last `-`
/// followed by a digit.
fn split_name_version(s: &str) -> Option<(&str, &str)> {
    let i = s.rfind('-')?;
    let (n, v) = (&s[..i], &s[i + 1..]);
    (!n.is_empty() && v.as_bytes().first().is_some_and(u8::is_ascii_digit)).then_some((n, v))
}

/// Numeric sort key of a version (`1.10.0` after `1.9.3`; pre-release suffixes ignored).
pub fn version_key(v: &str) -> Vec<u64> {
    v.split(['.', '-', '+'])
        .map_while(|p| p.parse::<u64>().ok())
        .collect()
}

/// `mix archive.install hex <archive> <version> --force`.
pub fn install_archive_command(archive: ArchiveName, version: &str) -> MixCommand {
    MixCommand {
        args: vec![
            "archive.install".into(),
            "hex".into(),
            archive.package().into(),
            version.into(),
            "--force".into(),
        ],
    }
}

/// `mix local.hex --force`.
pub fn install_hex_command() -> MixCommand {
    MixCommand {
        args: vec!["local.hex".into(), "--force".into()],
    }
}

/// `mix local.rebar --force`.
pub fn install_rebar_command() -> MixCommand {
    MixCommand {
        args: vec!["local.rebar".into(), "--force".into()],
    }
}

/// `mix help <task>` (read to learn which options the installed version has).
pub fn help_command(archive: ArchiveName) -> MixCommand {
    MixCommand {
        args: vec!["help".into(), archive.task().into()],
    }
}

/// The `--flags` a task's `mix help` text lists (`` * `--no-ecto` - … ``, `--database`,
/// `--with-args`): every backquoted or bare token starting with `--`, up to the first
/// character that cannot be in a flag.
pub fn help_flags(text: &str) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    let b = text.as_bytes();
    let mut i = 0;
    while i + 2 < b.len() {
        let at_start = i == 0 || !(b[i - 1].is_ascii_alphanumeric() || b[i - 1] == b'-');
        if at_start && b[i] == b'-' && b[i + 1] == b'-' && b[i + 2].is_ascii_alphabetic() {
            let mut j = i + 2;
            while j < b.len() && (b[j].is_ascii_alphanumeric() || b[j] == b'-' || b[j] == b'_') {
                j += 1;
            }
            out.insert(text[i..j].trim_end_matches('-').to_owned());
            i = j;
        } else {
            i += 1;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mix_paths_follow_mix() {
        let home = Some(PathBuf::from("/h"));
        let none = |_: &str| None::<OsString>;
        let p = MixPaths::from_lookup(none, home.clone()).unwrap();
        assert_eq!(p.home, PathBuf::from("/h/.mix"));
        assert_eq!(p.archives, PathBuf::from("/h/.mix/archives"));
        let mh = |n: &str| (n == "MIX_HOME").then(|| OsString::from("/m"));
        assert_eq!(
            MixPaths::from_lookup(mh, home.clone()).unwrap().archives,
            PathBuf::from("/m/archives")
        );
        let xdg = |n: &str| match n {
            "MIX_XDG" => Some(OsString::from("true")),
            _ => None,
        };
        assert_eq!(
            MixPaths::from_lookup(xdg, home.clone()).unwrap().home,
            PathBuf::from("/h/.local/share/mix")
        );
        let ar = |n: &str| (n == "MIX_ARCHIVES").then(|| OsString::from("/a"));
        let p = MixPaths::from_lookup(ar, home).unwrap();
        assert_eq!(p.archives, PathBuf::from("/a"));
        assert_eq!(
            p.local_rebar((1, 20), 29),
            PathBuf::from("/h/.mix/elixir/1-20-otp-29/rebar3")
        );
    }

    #[test]
    fn scan_finds_archive_dirs_and_ez_files() {
        let dir = std::env::temp_dir().join(format!("iridis-np-archives-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        for d in ["hex-2.8.0", "phx_new-1.7.21", "phx_new-1.8.19", "README"] {
            std::fs::create_dir_all(dir.join(d)).unwrap();
        }
        std::fs::write(dir.join("igniter_new-0.5.35.ez"), b"").unwrap();
        let a = Archives::scan(&dir);
        assert!(a.has_hex());
        assert_eq!(a.generator(ArchiveName::PhxNew).unwrap().version, "1.8.19");
        assert_eq!(
            a.generator(ArchiveName::IgniterNew).unwrap().version,
            "0.5.35"
        );
        assert_eq!(a.all.len(), 4);
        assert_eq!(Archives::scan(&dir.join("missing")).all.len(), 0);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn versions_sort_numerically() {
        assert!(version_key("1.10.0") > version_key("1.9.3"));
        assert_eq!(version_key("1.8.0-rc.1"), [1, 8, 0]);
    }

    #[test]
    fn help_flags_reads_phx_new_help() {
        let text = "  * `--umbrella` - generate an umbrella project,\n  \
                    * `--no-assets` - equivalent to `--no-esbuild` and `--no-tailwind`\n  \
                    * `-v`, `--version` - prints\n    $ mix phx.new ~/x --no-html --no-assets\n \
                    use --with-args=\"--no-ecto\" and a-b--c";
        let f = help_flags(text);
        let want: BTreeSet<String> = [
            "--umbrella",
            "--no-assets",
            "--no-esbuild",
            "--no-tailwind",
            "--version",
            "--no-html",
            "--with-args",
            "--no-ecto",
        ]
        .into_iter()
        .map(String::from)
        .collect();
        assert_eq!(f, want);
    }

    #[test]
    fn install_commands() {
        assert_eq!(
            install_archive_command(ArchiveName::PhxNew, "1.8.19").display(),
            "mix archive.install hex phx_new 1.8.19 --force"
        );
        assert_eq!(install_hex_command().display(), "mix local.hex --force");
        assert_eq!(install_rebar_command().display(), "mix local.rebar --force");
        assert_eq!(
            help_command(ArchiveName::IgniterNew).display(),
            "mix help igniter.new"
        );
    }
}
