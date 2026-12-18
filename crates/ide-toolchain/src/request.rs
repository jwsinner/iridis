//! What versions a project asks for, read as data (safe for untrusted projects, G9).
//!
//! Sources, highest precedence first (ADR 0383):
//! 1. `MISE_/ASDF_<TOOL>_VERSION`, `mise.toml` and its variants and `.tool-versions`, as
//!    [`ide_mix::decl::discover`] reads them (the version managers' own rules);
//! 2. `.elixir-version` (one line, `1.19.7` or `1.19.7-otp-28`), nearest ancestor first,
//!    for Elixir only, when nothing above declares Elixir.
//!
//! A request from an untrusted project only *suggests* what to install: nothing is
//! downloaded without the user's click, and installing never runs project code.

use std::path::{Path, PathBuf};

use ide_mix::decl::{Declarations, ToolName};

/// A version request for one tool, as the user's files write it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum VersionReq {
    /// Dotted version or prefix: `1.19.7`, `1.19`, `28.5.0.10`, `28`. An exact match in the
    /// catalog wins; otherwise the newest version that starts with these components (mise's
    /// fuzzy rule).
    Version(String),
    /// `latest`: the newest stable release.
    Latest,
    /// Something no prebuilt download can satisfy (`system`, `path:…`, `ref:…`, a branch).
    NotInstallable(String),
}

impl VersionReq {
    /// Parses one spec. `v1.19.7` and `OTP-28.5` are accepted. Elixir's asdf/mise suffix
    /// `-otp-28` is not handled here (see [`ElixirReq::parse`]).
    pub fn parse(spec: &str) -> Self {
        let s = spec.trim();
        if s.eq_ignore_ascii_case("latest") {
            return Self::Latest;
        }
        let bare = s
            .strip_prefix('v')
            .or_else(|| s.strip_prefix("OTP-"))
            .unwrap_or(s);
        let ok = !bare.is_empty()
            && bare
                .split(['.', '-'])
                .next()
                .is_some_and(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()))
            && bare
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-');
        if ok {
            Self::Version(bare.to_owned())
        } else {
            Self::NotInstallable(s.to_owned())
        }
    }

    /// True if `version` satisfies this request as a prefix (component-wise).
    pub fn matches(&self, version: &str) -> bool {
        match self {
            Self::Version(p) => {
                let mut a = p.split('.');
                let mut b = version.split('.');
                loop {
                    match (a.next(), b.next()) {
                        (None, _) => return true,
                        (Some(x), Some(y)) if x == y => {}
                        _ => return false,
                    }
                }
            }
            Self::Latest => true,
            Self::NotInstallable(_) => false,
        }
    }
}

impl std::fmt::Display for VersionReq {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Version(v) => f.write_str(v),
            Self::Latest => f.write_str("latest"),
            Self::NotInstallable(s) => f.write_str(s),
        }
    }
}

/// An Elixir request: the version, plus the OTP major an asdf/mise spec names
/// (`1.19.7-otp-28`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ElixirReq {
    /// The version part.
    pub version: VersionReq,
    /// The `-otp-N` suffix, if any.
    pub otp: Option<u32>,
}

impl ElixirReq {
    /// Parses `1.19.7`, `1.19.7-otp-28`, `1.19`, `latest`, `system`, `ref:v1.19`.
    pub fn parse(spec: &str) -> Self {
        let s = spec.trim();
        if let Some((v, otp)) = s.rsplit_once("-otp-")
            && let Ok(otp) = otp.parse::<u32>()
        {
            return Self {
                version: VersionReq::parse(v),
                otp: Some(otp),
            };
        }
        Self {
            version: VersionReq::parse(s),
            otp: None,
        }
    }
}

impl std::fmt::Display for ElixirReq {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.version)?;
        if let Some(o) = self.otp {
            write!(f, "-otp-{o}")?;
        }
        Ok(())
    }
}

/// What the project (or the user's global files) asks for.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Requested {
    /// Elixir, if requested.
    pub elixir: Option<ElixirReq>,
    /// Erlang/OTP, if requested.
    pub otp: Option<VersionReq>,
    /// The file (or variable name) that asked for Elixir.
    pub elixir_source: Option<PathBuf>,
    /// The file (or variable name) that asked for OTP.
    pub otp_source: Option<PathBuf>,
}

impl Requested {
    /// True if nothing is requested.
    pub fn is_empty(&self) -> bool {
        self.elixir.is_none() && self.otp.is_none()
    }

    /// From resolution's declarations plus `.elixir-version` (see the module docs). Reads
    /// at most one small file per ancestor of `project` when no Elixir is declared.
    pub fn from_declarations(decls: &Declarations, project: Option<&Path>) -> Self {
        let mut r = Self::default();
        if let Some(d) = decls.get(ToolName::Elixir) {
            r.elixir = Some(ElixirReq::parse(&d.spec));
            r.elixir_source = Some(d.source.clone());
        } else if let Some((spec, file)) = project.and_then(elixir_version_file) {
            r.elixir = Some(ElixirReq::parse(&spec));
            r.elixir_source = Some(file);
        }
        if let Some(d) = decls.get(ToolName::Erlang) {
            r.otp = Some(VersionReq::parse(&d.spec));
            r.otp_source = Some(d.source.clone());
        }
        r
    }

    /// Reads the declarations for `project` (files only) and builds the request.
    pub fn discover(project: Option<&Path>, env: &ide_mix::HostEnv) -> Self {
        Self::from_declarations(&ide_mix::decl::discover(project, env), project)
    }
}

/// The nearest `.elixir-version` at or above `dir`: its first non-empty, non-comment line.
pub fn elixir_version_file(dir: &Path) -> Option<(String, PathBuf)> {
    for d in dir.ancestors() {
        let p = d.join(".elixir-version");
        let Ok(meta) = std::fs::metadata(&p) else {
            continue;
        };
        if !meta.is_file() || meta.len() > 4096 {
            continue;
        }
        let text = std::fs::read_to_string(&p).ok()?;
        let line = text
            .lines()
            .map(str::trim)
            .find(|l| !l.is_empty() && !l.starts_with('#'))?;
        return Some((line.to_owned(), p));
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_specs() {
        assert_eq!(
            VersionReq::parse("28.5.0.10"),
            VersionReq::Version("28.5.0.10".into())
        );
        assert_eq!(
            VersionReq::parse("OTP-28.5"),
            VersionReq::Version("28.5".into())
        );
        assert_eq!(
            VersionReq::parse("v1.19"),
            VersionReq::Version("1.19".into())
        );
        assert_eq!(VersionReq::parse(" latest "), VersionReq::Latest);
        assert_eq!(
            VersionReq::parse("1.21.0-rc.0"),
            VersionReq::Version("1.21.0-rc.0".into())
        );
        for bad in [
            "system",
            "ref:v1.19",
            "path:/opt/x",
            "main",
            "",
            "1.19 && rm",
        ] {
            assert!(
                matches!(VersionReq::parse(bad), VersionReq::NotInstallable(_)),
                "{bad}"
            );
        }
        let e = ElixirReq::parse("1.19.7-otp-28");
        assert_eq!(e.version, VersionReq::Version("1.19.7".into()));
        assert_eq!(e.otp, Some(28));
        assert_eq!(e.to_string(), "1.19.7-otp-28");
        assert_eq!(ElixirReq::parse("1.19").otp, None);
    }

    #[test]
    fn prefix_matching() {
        let r = VersionReq::Version("28".into());
        assert!(r.matches("28.5.0.10"));
        assert!(r.matches("28"));
        assert!(!r.matches("2.8"));
        assert!(!r.matches("280.1"));
        let r = VersionReq::Version("1.19".into());
        assert!(r.matches("1.19.7"));
        assert!(!r.matches("1.1.9"));
        assert!(!r.matches("1.190.0"));
        assert!(!VersionReq::NotInstallable("system".into()).matches("1.19.7"));
    }

    #[test]
    fn elixir_version_file_and_precedence() {
        let d = std::env::temp_dir().join(format!("ide-toolchain-req-{}", std::process::id()));
        let proj = d.join("ws").join("proj");
        std::fs::create_dir_all(&proj).unwrap();
        std::fs::write(d.join("ws/.elixir-version"), "# pinned\n\n1.19.7-otp-27\n").unwrap();
        let env = ide_mix::HostEnv::from_vars([("HOME", d.join("home"))]);
        let r = Requested::discover(Some(&proj), &env);
        assert_eq!(r.elixir.as_ref().unwrap().otp, Some(27));
        assert_eq!(
            r.elixir_source.as_deref(),
            Some(d.join("ws/.elixir-version").as_path())
        );
        assert!(r.otp.is_none());

        // .tool-versions wins over .elixir-version.
        std::fs::write(
            proj.join(".tool-versions"),
            "elixir 1.20.5-otp-29\nerlang 29.2\n",
        )
        .unwrap();
        let r = Requested::discover(Some(&proj), &env);
        assert_eq!(
            r.elixir.unwrap().version,
            VersionReq::Version("1.20.5".into())
        );
        assert_eq!(r.otp, Some(VersionReq::Version("29.2".into())));
        let _ = std::fs::remove_dir_all(&d);
    }
}
