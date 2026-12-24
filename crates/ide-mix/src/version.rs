//! Elixir and Erlang/OTP version numbers.

use std::cmp::Ordering;
use std::fmt;

/// An Elixir version, `major.minor.patch` with an optional pre-release tag (`1.21.0-rc.0`).
///
/// Ordering follows SemVer for the parts Elixir uses: a pre-release sorts before the release
/// with the same numbers; pre-release tags compare as strings.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct ElixirVersion {
    /// Major version (`1`).
    pub major: u32,
    /// Minor version (`20`).
    pub minor: u32,
    /// Patch version (`5`).
    pub patch: u32,
    /// Pre-release tag without the dash (`rc.0`), if any.
    pub pre: Option<String>,
}

impl ElixirVersion {
    /// Parses `1.20.5`, `1.21.0-rc.0`, or `v1.20.5`. Build metadata (`+...`) is ignored.
    /// Returns `None` for anything else.
    pub fn parse(s: &str) -> Option<Self> {
        let s = s.trim();
        let s = s.strip_prefix('v').unwrap_or(s);
        let s = s.split('+').next()?;
        let (nums, pre) = match s.split_once('-') {
            Some((n, p)) if !p.is_empty() => (n, Some(p.to_owned())),
            Some(_) => return None,
            None => (s, None),
        };
        let mut it = nums.split('.');
        let major = it.next()?.parse().ok()?;
        let minor = it.next()?.parse().ok()?;
        let patch = it.next()?.parse().ok()?;
        if it.next().is_some() {
            return None;
        }
        Some(Self {
            major,
            minor,
            patch,
            pre,
        })
    }

    /// True for a release without a pre-release tag.
    pub fn is_stable(&self) -> bool {
        self.pre.is_none()
    }

    /// `(major, minor)`.
    pub fn minor_pair(&self) -> (u32, u32) {
        (self.major, self.minor)
    }
}

impl Ord for ElixirVersion {
    fn cmp(&self, other: &Self) -> Ordering {
        (self.major, self.minor, self.patch)
            .cmp(&(other.major, other.minor, other.patch))
            .then_with(|| match (&self.pre, &other.pre) {
                (None, None) => Ordering::Equal,
                (None, Some(_)) => Ordering::Greater,
                (Some(_), None) => Ordering::Less,
                (Some(a), Some(b)) => a.cmp(b),
            })
    }
}

impl PartialOrd for ElixirVersion {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl fmt::Display for ElixirVersion {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}.{}", self.major, self.minor, self.patch)?;
        if let Some(p) = &self.pre {
            write!(f, "-{p}")?;
        }
        Ok(())
    }
}

/// An Erlang/OTP release: its major number and, when known, the full version
/// (`28.5.0.10`, read from `releases/<major>/OTP_VERSION`).
///
/// Invariant: `full` starts with `major` followed by `.` or is exactly `major`.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct OtpVersion {
    /// OTP major release (`28`).
    pub major: u32,
    /// Full version as the installation reports it (`28.5.0.10`), or just the major.
    pub full: String,
}

impl OtpVersion {
    /// Parses `28`, `28.5.0.10`, `OTP-28.5`, `26.2.5.6 **` (patched; the marker is dropped)
    /// or `29.0-rc1` (pre-release suffixes are kept in `full`). Returns `None` if there is no leading major number.
    pub fn parse(s: &str) -> Option<Self> {
        // The first word: a patched release's `OTP_VERSION` ends in ` **` (IEX-10).
        let s = s.split_whitespace().next()?;
        let s = s.strip_prefix("OTP-").unwrap_or(s);
        let digits = s.bytes().take_while(u8::is_ascii_digit).count();
        if digits == 0 {
            return None;
        }
        let rest = &s[digits..];
        if !(rest.is_empty() || rest.starts_with('.') || rest.starts_with('-')) {
            return None;
        }
        Some(Self {
            major: s[..digits].parse().ok()?,
            full: s.to_owned(),
        })
    }

    /// Only the major is known.
    pub fn major_only(major: u32) -> Self {
        Self {
            major,
            full: major.to_string(),
        }
    }
}

impl fmt::Display for OtpVersion {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.full)
    }
}

/// Compares dotted version strings numerically part by part (`1.19.10` > `1.19.9`,
/// `28.5.0.10` > `28.5`), non-numeric parts as strings. Used to pick the newest
/// installation directory that matches a fuzzy request such as `1.19` or `28`.
pub(crate) fn cmp_loose(a: &str, b: &str) -> Ordering {
    let mut ia = a.split(['.', '-']);
    let mut ib = b.split(['.', '-']);
    loop {
        match (ia.next(), ib.next()) {
            (None, None) => return Ordering::Equal,
            (None, Some(_)) => return Ordering::Less,
            (Some(_), None) => return Ordering::Greater,
            (Some(x), Some(y)) => {
                let o = match (x.parse::<u64>(), y.parse::<u64>()) {
                    (Ok(p), Ok(q)) => p.cmp(&q),
                    _ => x.cmp(y),
                };
                if o != Ordering::Equal {
                    return o;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn elixir_versions() {
        let v = ElixirVersion::parse("1.20.5").unwrap();
        assert_eq!(
            (v.major, v.minor, v.patch, v.pre.as_deref()),
            (1, 20, 5, None)
        );
        let rc = ElixirVersion::parse("v1.21.0-rc.0").unwrap();
        assert_eq!(rc.pre.as_deref(), Some("rc.0"));
        assert!(!rc.is_stable());
        assert!(rc < ElixirVersion::parse("1.21.0").unwrap());
        assert!(rc > ElixirVersion::parse("1.20.5").unwrap());
        assert_eq!(rc.to_string(), "1.21.0-rc.0");
        for bad in ["", "1.20", "1.20.x", "1.2.3.4", "1.2.3-"] {
            assert_eq!(ElixirVersion::parse(bad), None, "{bad}");
        }
    }

    #[test]
    fn otp_versions() {
        let v = OtpVersion::parse("28.5.0.10\n").unwrap();
        assert_eq!((v.major, v.full.as_str()), (28, "28.5.0.10"));
        assert_eq!(OtpVersion::parse("OTP-27").unwrap().major, 27);
        assert_eq!(OtpVersion::parse("29.0-rc1").unwrap().full, "29.0-rc1");
        assert_eq!(OtpVersion::parse("x28"), None);
        assert_eq!(OtpVersion::parse("28x"), None);
    }

    /// IEX-10: what installs write in `OTP_VERSION`. `otp_patch_apply` marks a patched
    /// release with ` **`; Iridis reports the release number (a declared `26.2.5.6` matches).
    #[test]
    fn otp_versions_as_installs_write_them() {
        let patched = OtpVersion::parse("26.2.5.6 **\n").unwrap();
        assert_eq!((patched.major, patched.full.as_str()), (26, "26.2.5.6"));
        assert_eq!(
            OtpVersion::parse("27.3.4.21\r\n").unwrap().full,
            "27.3.4.21"
        );
        assert_eq!(OtpVersion::parse("28.0-rc1 **").unwrap().full, "28.0-rc1");
        // Source builds of Elixir: `VERSION` says `-dev`; `elixir --version` adds the commit.
        let dev = ElixirVersion::parse("1.21.0-dev").unwrap();
        assert_eq!(dev.pre.as_deref(), Some("dev"));
        assert_eq!(
            crate::toolchain::parse_version(
                "Erlang/OTP 28 [erts-16.0] [source] [64-bit]\n\nElixir 1.21.0-dev (abc1234) (compiled with Erlang/OTP 28)\n"
            ),
            Some(("1.21.0-dev".to_owned(), Some("28".to_owned())))
        );
    }

    #[test]
    fn loose_ordering() {
        assert_eq!(
            cmp_loose("1.19.10-otp-28", "1.19.9-otp-28"),
            Ordering::Greater
        );
        assert_eq!(cmp_loose("28.5.0.10", "28.5"), Ordering::Greater);
        assert_eq!(cmp_loose("27.3", "28"), Ordering::Less);
    }
}
