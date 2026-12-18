//! Static version facts from an installation's files, without running it:
//!
//! - Elixir: `<root>/VERSION`, else `{vsn,"..."}` in `<root>/lib/elixir/ebin/elixir.app`.
//! - OTP: `<root>/releases/start_erl.data` (`<erts> <major>`), then
//!   `<root>/releases/<major>/OTP_VERSION` (full version such as `28.5.0.10`).
//!
//! Roots come from canonical executable paths: `<root>/bin/elixir`, `<root>/bin/erl` or
//! `<root>/erts-<v>/bin/erl`. This covers official builds, hex.pm builds, Homebrew, distro
//! packages, kerl/asdf/mise installs and the Windows installers. What a static read cannot
//! know (the OTP release Elixir was compiled with) comes from the runtime probe.

use std::io::Read;
use std::path::{Path, PathBuf};

use crate::version::{ElixirVersion, OtpVersion};

/// Reads at most `max` bytes of a file as UTF-8 (lossy).
fn read_prefix(p: &Path, max: usize) -> Option<String> {
    let f = std::fs::File::open(p).ok()?;
    let mut buf = Vec::with_capacity(max.min(4096));
    f.take(max as u64).read_to_end(&mut buf).ok()?;
    Some(String::from_utf8_lossy(&buf).into_owned())
}

/// Installation root of an `elixir`/`mix`/`iex` executable (`<root>/bin/<tool>`).
pub fn elixir_root(tool: &Path) -> Option<PathBuf> {
    let bin = tool.parent()?;
    let root = bin.parent()?;
    (bin.file_name()? == "bin").then(|| root.to_owned())
}

/// Installation root of an `erl` executable: `<root>/bin/erl` or `<root>/erts-<v>/bin/erl`.
pub fn otp_root(erl: &Path) -> Option<PathBuf> {
    let bin = erl.parent()?;
    if bin.file_name()? != "bin" {
        return None;
    }
    let up = bin.parent()?;
    let is_erts = up
        .file_name()
        .and_then(|n| n.to_str())
        .is_some_and(|n| n.starts_with("erts-"));
    Some(if is_erts { up.parent()? } else { up }.to_owned())
}

/// Elixir version of the installation at `root`.
pub fn read_elixir_version(root: &Path) -> Option<ElixirVersion> {
    if let Some(v) = read_prefix(&root.join("VERSION"), 64).and_then(|s| ElixirVersion::parse(&s)) {
        return Some(v);
    }
    let app = read_prefix(&root.join("lib/elixir/ebin/elixir.app"), 4096)?;
    let i = app.find("{vsn,")?;
    let rest = &app[i + 5..];
    let start = rest.find('"')? + 1;
    let end = start + rest[start..].find('"')?;
    ElixirVersion::parse(&rest[start..end])
}

/// OTP release and ERTS version of the installation at `root`.
pub fn read_otp(root: &Path) -> Option<(OtpVersion, Option<String>)> {
    let releases = root.join("releases");
    let start = read_prefix(&releases.join("start_erl.data"), 128);
    let mut erts = None;
    let mut major: Option<u32> = None;
    if let Some(s) = &start {
        let mut w = s.split_whitespace();
        erts = w.next().map(str::to_owned);
        major = w.next().and_then(|m| m.parse().ok());
    }
    if major.is_none() {
        // No start_erl.data: the newest numeric release directory.
        major = std::fs::read_dir(&releases)
            .ok()?
            .flatten()
            .filter_map(|e| e.file_name().to_str()?.parse::<u32>().ok())
            .max();
    }
    let major = major?;
    if erts.is_none() {
        erts = std::fs::read_dir(root).ok().and_then(|rd| {
            rd.flatten()
                .filter_map(|e| {
                    e.file_name()
                        .to_str()?
                        .strip_prefix("erts-")
                        .map(str::to_owned)
                })
                .max_by(|a, b| crate::version::cmp_loose(a, b))
        });
    }
    let otp = read_prefix(&releases.join(major.to_string()).join("OTP_VERSION"), 64)
        .and_then(|s| OtpVersion::parse(&s))
        .filter(|v| v.major == major)
        .unwrap_or_else(|| OtpVersion::major_only(major));
    Some((otp, erts))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::TempDir;

    #[test]
    fn roots() {
        assert_eq!(
            elixir_root(Path::new("/opt/ex/bin/elixir")),
            Some(PathBuf::from("/opt/ex"))
        );
        assert_eq!(elixir_root(Path::new("/opt/ex/elixir")), None);
        assert_eq!(
            otp_root(Path::new("/usr/lib/erlang/bin/erl")),
            Some(PathBuf::from("/usr/lib/erlang"))
        );
        assert_eq!(
            otp_root(Path::new("/usr/lib/erlang/erts-16.4/bin/erl")),
            Some(PathBuf::from("/usr/lib/erlang"))
        );
    }

    #[test]
    fn reads_versions() {
        let t = TempDir::new("inspect");
        let otp_bin = t.fake_otp("otp", "28.5.0.10", "16.4.0.9");
        let (otp, erts) = read_otp(otp_bin.parent().unwrap()).unwrap();
        assert_eq!((otp.major, otp.full.as_str()), (28, "28.5.0.10"));
        assert_eq!(erts.as_deref(), Some("16.4.0.9"));

        let ex_bin = t.fake_elixir("ex", "1.19.7", None);
        let root = ex_bin.parent().unwrap();
        assert_eq!(read_elixir_version(root).unwrap().to_string(), "1.19.7");
        std::fs::remove_file(root.join("VERSION")).unwrap();
        assert_eq!(read_elixir_version(root).unwrap().to_string(), "1.19.7");

        // No start_erl.data: newest release dir and erts dir.
        t.write("otp2/releases/27/OTP_VERSION", "27.3.4.21\n");
        t.mkdir("otp2/releases/RELEASES.d");
        t.mkdir("otp2/erts-15.2.7.16");
        t.mkdir("otp2/erts-15.2.7.9");
        let (otp, erts) = read_otp(&t.path().join("otp2")).unwrap();
        assert_eq!(otp.full, "27.3.4.21");
        assert_eq!(erts.as_deref(), Some("15.2.7.16"));
        assert_eq!(read_otp(&t.path().join("none")), None);
    }
}
