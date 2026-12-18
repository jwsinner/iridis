//! Runtime toolchain probe: one `elixir -e <code>` boot (≈ 150 ms on Linux) that reports
//! what static files cannot: the OTP release Elixir was compiled with, the OTP installation
//! it actually runs on, and whether the standard-library `JSON` module exists (needed by the
//! project probe, spec §8.4). Trusted projects only.
//!
//! The code avoids `"`, `%`, `!`, `^`, `&`, `|`, `<` and `>` so it passes through
//! `cmd.exe` and `elixir.bat` argument handling on Windows unchanged; strings are built with
//! `~s()` sigils. Output is one tab-separated line tagged `IRIDIS-PROBE-1`, so stray output
//! (warnings, banners) cannot be mistaken for it.

use std::path::PathBuf;

use crate::version::{ElixirVersion, OtpVersion};

/// Output tag of the probe line.
pub(crate) const TAG: &str = "IRIDIS-PROBE-1";

/// The probe code passed to `elixir -e`.
pub(crate) const CODE: &str = "IO.puts(Enum.join([~s(IRIDIS-PROBE-1), System.version(), \
System.otp_release(), to_string(System.build_info()[:otp_release]), \
to_string(:erlang.system_info(:version)), String.trim(to_string(elem(File.read(Path.join([\
to_string(:code.root_dir()), ~s(releases), System.otp_release(), ~s(OTP_VERSION)])), 1))), \
to_string(:code.root_dir()), to_string(Code.ensure_loaded?(JSON))], List.to_string([9])))";

/// What the running toolchain reported.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RuntimeInfo {
    /// `System.version()`.
    pub elixir: ElixirVersion,
    /// OTP release the VM runs (full version when `OTP_VERSION` was readable).
    pub otp: OtpVersion,
    /// OTP major Elixir was compiled with (`System.build_info()[:otp_release]`).
    pub compiled_with: Option<u32>,
    /// ERTS version (`erlang:system_info(version)`).
    pub erts: String,
    /// `code:root_dir()`: the OTP installation the VM runs from.
    pub otp_root: PathBuf,
    /// Standard-library `JSON` is available.
    pub json: bool,
}

/// Parses the probe's stdout. `None` if no well-formed probe line is present.
pub(crate) fn parse(stdout: &str) -> Option<RuntimeInfo> {
    let line = stdout
        .lines()
        .find(|l| l.starts_with(TAG) && l.as_bytes().get(TAG.len()) == Some(&b'\t'))?;
    let f: Vec<&str> = line.trim_end_matches('\r').split('\t').collect();
    if f.len() != 8 {
        return None;
    }
    let elixir = ElixirVersion::parse(f[1])?;
    let major: u32 = f[2].parse().ok()?;
    let otp = OtpVersion::parse(f[5])
        .filter(|v| v.major == major)
        .unwrap_or_else(|| OtpVersion::major_only(major));
    Some(RuntimeInfo {
        elixir,
        otp,
        compiled_with: f[3].parse().ok(),
        erts: f[4].to_owned(),
        otp_root: PathBuf::from(f[6]),
        json: f[7] == "true",
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn code_is_shell_safe() {
        for c in ['"', '%', '!', '^', '&', '|', '<', '>', '\n', '\r', '\''] {
            assert!(!CODE.contains(c), "probe code contains {c:?}");
        }
        assert!(CODE.contains(TAG));
    }

    #[test]
    fn parses_probe_line() {
        let out = "warning: noise\nIRIDIS-PROBE-1\t1.19.7\t28\t27\t16.4.0.9\t28.5.0.10\t/opt/otp\ttrue\r\n";
        let r = parse(out).unwrap();
        assert_eq!(r.elixir.to_string(), "1.19.7");
        assert_eq!(r.otp.full, "28.5.0.10");
        assert_eq!(r.compiled_with, Some(27));
        assert_eq!(r.erts, "16.4.0.9");
        assert_eq!(r.otp_root, PathBuf::from("/opt/otp"));
        assert!(r.json);
        // Unreadable OTP_VERSION (`elem` of an error tuple is the reason atom).
        let r = parse("IRIDIS-PROBE-1\t1.17.3\t26\t\t14.2\tenoent\t/x\tfalse").unwrap();
        assert_eq!(
            (r.otp.full.as_str(), r.compiled_with, r.json),
            ("26", None, false)
        );
        assert!(parse("IRIDIS-PROBE-10\t1").is_none());
        assert!(parse("garbage").is_none());
    }
}
