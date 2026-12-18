//! Choosing the Elixir/OTP pair to install (ADR 0383).
//!
//! - Nothing requested: the newest supported cell's tested versions (ADR 0050), today
//!   Elixir 1.20.5 on OTP 29.2: the newest pair Expert and the window support.
//! - Elixir requested: the newest matching Elixir; OTP from the request's `-otp-N`, else the
//!   project's OTP request, else the newest OTP major that is in the window for that Elixir
//!   minor, else the newest the Elixir release supports.
//! - Only OTP requested: the newest Elixir in the window that supports it, else the newest
//!   Elixir that does.
//! - Versions: an exact catalog entry wins; otherwise the newest entry the request is a
//!   prefix of. The Elixir zip is the one built for the chosen OTP major, capped at the
//!   newest OTP the Elixir minor is built for (`install.sh`'s rule).
//! - A pair outside Elixir's compatibility table is refused; a pair outside the supported
//!   window, or one Expert does not support, is allowed with a warning (the project asked).

use std::cmp::Ordering;
use std::fmt;

use ide_mix::ElixirVersion;
use ide_mix::window::{self, WindowStatus};

use crate::catalog::{Catalog, Tool};
use crate::compat::{self, ExpertSupport};
use crate::request::{Requested, VersionReq};

/// The pair to install.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Selection {
    /// OTP full version (`29.2`).
    pub otp: String,
    /// Elixir version.
    pub elixir: ElixirVersion,
    /// OTP major of the Elixir zip.
    pub elixir_otp: u32,
    /// Why this pair, for the confirmation text.
    pub reason: String,
    /// Things the user should know before confirming.
    pub warnings: Vec<String>,
}

impl Selection {
    /// `Elixir 1.20.5 (OTP 29 build) on Erlang/OTP 29.2`.
    pub fn label(&self) -> String {
        format!(
            "Elixir {} (OTP {} build) on Erlang/OTP {}",
            self.elixir, self.elixir_otp, self.otp
        )
    }

    /// OTP major.
    pub fn otp_major(&self) -> u32 {
        otp_major(&self.otp).unwrap_or(0)
    }
}

/// Why nothing can be selected. `Display` is user-facing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SelectError {
    /// The request cannot be met by a prebuilt download (`system`, `ref:`, `path:`).
    NotInstallable {
        /// Tool.
        tool: Tool,
        /// The spec as written.
        spec: String,
    },
    /// No known version matches. `online` says whether the publishers' lists were used.
    NoMatch {
        /// Tool.
        tool: Tool,
        /// The spec as written.
        spec: String,
        /// Whether the catalog was the online one.
        online: bool,
    },
    /// The requested pair is outside Elixir's compatibility table.
    Incompatible {
        /// Elixir.
        elixir: ElixirVersion,
        /// OTP.
        otp: String,
    },
    /// No Elixir zip exists for this Elixir on a usable OTP major.
    NoElixirBuild {
        /// Elixir.
        elixir: ElixirVersion,
        /// OTP major wanted.
        otp: u32,
    },
}

impl fmt::Display for SelectError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotInstallable { tool, spec } => write!(
                f,
                "{tool} \"{spec}\" cannot be installed from a prebuilt download; install it \
                 with your version manager or change the version file."
            ),
            Self::NoMatch {
                tool,
                spec,
                online: false,
            } => write!(
                f,
                "{tool} {spec} is not in the versions Iridis knows offline; checking the \
                 publishers' version lists needs the network."
            ),
            Self::NoMatch { tool, spec, .. } => {
                write!(f, "No prebuilt {tool} release matches \"{spec}\".")
            }
            Self::Incompatible { elixir, otp } => {
                let range = compat::otp_range(elixir).map_or("an unknown range".to_owned(), |r| {
                    format!("OTP {}–{}", r.start(), r.end())
                });
                write!(
                    f,
                    "Elixir {elixir} does not support Erlang/OTP {otp} (it supports {range})."
                )
            }
            Self::NoElixirBuild { elixir, otp } => write!(
                f,
                "No precompiled Elixir {elixir} exists for OTP {otp} or older."
            ),
        }
    }
}

impl std::error::Error for SelectError {}

/// The OTP major of a full version string.
pub fn otp_major(v: &str) -> Option<u32> {
    v.split('.').next()?.parse().ok()
}

/// Compares dotted OTP versions numerically (`28.5.0.10` > `28.5.0.9` > `28.5`).
pub fn cmp_otp(a: &str, b: &str) -> Ordering {
    let num = |s: &str| -> Vec<u64> { s.split('.').map(|p| p.parse().unwrap_or(0)).collect() };
    num(a).cmp(&num(b))
}

/// The newest OTP version in `catalog` that `req` matches (exact entry first).
fn pick_otp<'a>(catalog: &'a Catalog, req: &VersionReq) -> Option<&'a str> {
    if let VersionReq::Version(v) = req
        && let Some(e) = catalog.otp.iter().find(|o| *o == v)
    {
        return Some(e);
    }
    catalog
        .otp
        .iter()
        .filter(|o| req.matches(o))
        .max_by(|a, b| cmp_otp(a, b))
        .map(String::as_str)
}

/// The newest OTP release of `major` in `catalog`.
fn newest_of_major(catalog: &Catalog, major: u32) -> Option<&str> {
    catalog
        .otp
        .iter()
        .filter(|o| otp_major(o) == Some(major))
        .max_by(|a, b| cmp_otp(a, b))
        .map(String::as_str)
}

/// The newest stable Elixir in `catalog` that `req` matches (exact entry first; an exact
/// pre-release is allowed when named).
fn pick_elixir(catalog: &Catalog, req: &VersionReq) -> Option<ElixirVersion> {
    if let VersionReq::Version(v) = req
        && let Some(exact) = ElixirVersion::parse(v)
        && catalog.elixir.iter().any(|(x, _)| *x == exact)
    {
        return Some(exact);
    }
    catalog
        .elixir
        .iter()
        .map(|(v, _)| v)
        .filter(|v| v.is_stable() && req.matches(&v.to_string()))
        .max()
        .cloned()
}

/// Chooses the pair for `req` from `catalog` (pure).
pub fn select(req: &Requested, catalog: &Catalog) -> Result<Selection, SelectError> {
    let mut reason = String::new();
    // Elixir.
    let elixir = match &req.elixir {
        Some(e) => {
            if let VersionReq::NotInstallable(s) = &e.version {
                return Err(SelectError::NotInstallable {
                    tool: Tool::Elixir,
                    spec: s.clone(),
                });
            }
            let v = pick_elixir(catalog, &e.version).ok_or_else(|| SelectError::NoMatch {
                tool: Tool::Elixir,
                spec: e.to_string(),
                online: catalog.online,
            })?;
            reason.push_str(&format!("Elixir {e} requested"));
            if let Some(src) = &req.elixir_source {
                reason.push_str(&format!(" by {}", file_label(src)));
            }
            Some(v)
        }
        None => None,
    };
    // OTP.
    let otp_req = req.otp.as_ref();
    if let Some(VersionReq::NotInstallable(s)) = otp_req {
        return Err(SelectError::NotInstallable {
            tool: Tool::Otp,
            spec: s.clone(),
        });
    }
    let requested_otp = match otp_req {
        Some(r) => Some(
            pick_otp(catalog, r)
                .ok_or_else(|| SelectError::NoMatch {
                    tool: Tool::Otp,
                    spec: r.to_string(),
                    online: catalog.online,
                })?
                .to_owned(),
        ),
        None => None,
    };
    if let (Some(r), Some(_)) = (otp_req, &requested_otp) {
        if !reason.is_empty() {
            reason.push_str("; ");
        }
        reason.push_str(&format!("Erlang/OTP {r} requested"));
        if let Some(src) = &req.otp_source {
            reason.push_str(&format!(" by {}", file_label(src)));
        }
    }

    let (elixir, otp) = match (elixir, requested_otp) {
        (None, None) => {
            let cell = window::WINDOW[0];
            let ex = catalog
                .elixir
                .iter()
                .map(|(v, _)| v)
                .filter(|v| v.is_stable() && v.minor_pair() == cell.elixir)
                .max()
                .cloned()
                .ok_or(SelectError::NoMatch {
                    tool: Tool::Elixir,
                    spec: format!("{}.{}", cell.elixir.0, cell.elixir.1),
                    online: catalog.online,
                })?;
            let otp = newest_of_major(catalog, cell.otp)
                .ok_or(SelectError::NoMatch {
                    tool: Tool::Otp,
                    spec: cell.otp.to_string(),
                    online: catalog.online,
                })?
                .to_owned();
            reason = "Nothing is requested by the project: the newest supported pair (the one \
                      Expert and Iridis are tested with)"
                .to_owned();
            (ex, otp)
        }
        (Some(ex), Some(otp)) => (ex, otp),
        (Some(ex), None) => {
            let hint = req.elixir.as_ref().and_then(|e| e.otp);
            let major = match hint {
                Some(m) => m,
                None => {
                    let in_window: Vec<u32> = window::WINDOW
                        .iter()
                        .filter(|c| c.elixir == ex.minor_pair())
                        .map(|c| c.otp)
                        .collect();
                    let range = compat::otp_range(&ex);
                    let candidates: Vec<u32> = match (&range, in_window.is_empty()) {
                        (_, false) => in_window,
                        (Some(r), true) => r.clone().rev().collect(),
                        (None, true) => vec![window::WINDOW[0].otp],
                    };
                    candidates
                        .into_iter()
                        .find(|m| newest_of_major(catalog, *m).is_some())
                        .ok_or(SelectError::NoMatch {
                            tool: Tool::Otp,
                            spec: format!("for Elixir {ex}"),
                            online: catalog.online,
                        })?
                }
            };
            let otp = newest_of_major(catalog, major)
                .ok_or(SelectError::NoMatch {
                    tool: Tool::Otp,
                    spec: major.to_string(),
                    online: catalog.online,
                })?
                .to_owned();
            reason.push_str(&format!("; Erlang/OTP {otp} is the newest OTP {major}"));
            (ex, otp)
        }
        (None, Some(otp)) => {
            let major = otp_major(&otp).unwrap_or(0);
            let stable = || {
                catalog
                    .elixir
                    .iter()
                    .map(|(v, _)| v)
                    .filter(|v| v.is_stable() && compat::supports(v, major))
            };
            let ex = stable()
                .filter(|v| {
                    window::WINDOW
                        .iter()
                        .any(|c| c.elixir == v.minor_pair() && c.otp == major)
                })
                .max()
                .or_else(|| stable().max())
                .cloned()
                .ok_or(SelectError::NoMatch {
                    tool: Tool::Elixir,
                    spec: format!("for OTP {otp}"),
                    online: catalog.online,
                })?;
            reason.push_str(&format!(
                "; Elixir {ex} is the newest supported Elixir on OTP {major}"
            ));
            (ex, otp)
        }
    };

    let major = otp_major(&otp).unwrap_or(0);
    if !compat::supports(&elixir, major) {
        return Err(SelectError::Incompatible { elixir, otp });
    }
    let want = compat::zip_otp(&elixir, major);
    let built = catalog.elixir_otps(&elixir).unwrap_or(&[]);
    let elixir_otp =
        built
            .iter()
            .copied()
            .filter(|o| *o <= want)
            .max()
            .ok_or(SelectError::NoElixirBuild {
                elixir: elixir.clone(),
                otp: want,
            })?;

    let mut warnings = Vec::new();
    if elixir_otp < major {
        warnings.push(format!(
            "Elixir {elixir} is published for OTP {elixir_otp} at newest; it runs on OTP \
             {major} but a build for OTP {major} would be preferable."
        ));
    }
    if let WindowStatus::Outside { reason } = window::classify(Some(&elixir), Some(major)) {
        warnings.push(format!(
            "{reason} The project will open in fallback mode (no language intelligence, \
             tests or runtime features)."
        ));
    }
    match compat::expert_support(Some(&elixir), Some(major)) {
        ExpertSupport::No(r) => warnings.push(r),
        ExpertSupport::Caveat(c) => warnings.push(c.to_owned()),
        ExpertSupport::Yes | ExpertSupport::Unknown => {}
    }
    Ok(Selection {
        otp,
        elixir,
        elixir_otp,
        reason,
        warnings,
    })
}

fn file_label(p: &std::path::Path) -> String {
    p.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| p.display().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::request::ElixirReq;

    fn req(elixir: Option<&str>, otp: Option<&str>) -> Requested {
        Requested {
            elixir: elixir.map(ElixirReq::parse),
            otp: otp.map(VersionReq::parse),
            elixir_source: elixir.map(|_| ".tool-versions".into()),
            otp_source: otp.map(|_| ".tool-versions".into()),
        }
    }

    fn online() -> Catalog {
        let mut c = Catalog::pinned();
        c.merge(Catalog {
            otp: vec![
                "26.2.5.9".into(),
                "26.2.5".into(),
                "25.3.2.18".into(),
                "28.5".into(),
            ],
            elixir: vec![
                (
                    ElixirVersion::parse("1.18.4").unwrap(),
                    vec![25, 26, 27, 28],
                ),
                (ElixirVersion::parse("1.19.6").unwrap(), vec![26, 27, 28]),
                (ElixirVersion::parse("1.15.8").unwrap(), vec![24, 25, 26]),
            ],
            online: true,
        });
        c
    }

    #[test]
    fn recommended_pair() {
        let s = select(&Requested::default(), &Catalog::pinned()).unwrap();
        assert_eq!(
            (s.elixir.to_string().as_str(), s.otp.as_str()),
            ("1.20.5", "29.2")
        );
        assert_eq!(s.elixir_otp, 29);
        assert!(s.warnings.is_empty(), "{:?}", s.warnings);
        assert!(s.label().contains("OTP 29 build"));
    }

    #[test]
    fn elixir_only() {
        let s = select(&req(Some("1.19.7"), None), &Catalog::pinned()).unwrap();
        assert_eq!((s.otp.as_str(), s.elixir_otp), ("28.5.0.10", 28));
        assert!(
            s.reason.contains("requested by .tool-versions"),
            "{}",
            s.reason
        );
        // -otp-N pins the major.
        let s = select(&req(Some("1.19.7-otp-27"), None), &Catalog::pinned()).unwrap();
        assert_eq!((s.otp.as_str(), s.elixir_otp), ("27.3.4.21", 27));
        assert!(s.warnings.iter().any(|w| w.contains("memory")));
        // Fuzzy: newest 1.19.
        let s = select(&req(Some("1.19"), None), &online()).unwrap();
        assert_eq!(s.elixir.to_string(), "1.19.7");
        // Outside the window: allowed, warned; OTP from the compatibility table.
        let s = select(&req(Some("1.18.4"), None), &online()).unwrap();
        assert_eq!(s.otp, "27.3.4.21");
        assert!(s.warnings.iter().any(|w| w.contains("fallback mode")));
    }

    #[test]
    fn otp_only_and_both() {
        let s = select(&req(None, Some("28")), &Catalog::pinned()).unwrap();
        assert_eq!(
            (s.elixir.to_string().as_str(), s.otp.as_str()),
            ("1.20.5", "28.5.0.10")
        );
        let s = select(&req(None, Some("26")), &online()).unwrap();
        assert_eq!(s.elixir.to_string(), "1.19.7");
        assert_eq!(s.otp, "26.2.5.9");
        // Exact entry beats prefix: 28.5 exists as a release.
        let s = select(&req(Some("1.19.7"), Some("28.5")), &online()).unwrap();
        assert_eq!(s.otp, "28.5");
        let s = select(&req(Some("1.20.5"), Some("29.2")), &Catalog::pinned()).unwrap();
        assert_eq!(s.elixir_otp, 29);
        // 1.20 does not support OTP 26.
        assert!(matches!(
            select(&req(Some("1.20.5"), Some("26")), &online()),
            Err(SelectError::Incompatible { .. })
        ));
        // 1.19 on OTP 29: incompatible (the table), not a silent otp-28 zip.
        assert!(matches!(
            select(&req(Some("1.19.7"), Some("29")), &Catalog::pinned()),
            Err(SelectError::Incompatible { .. })
        ));
    }

    #[test]
    fn errors() {
        let e = select(&req(Some("system"), None), &Catalog::pinned()).unwrap_err();
        assert!(matches!(e, SelectError::NotInstallable { .. }));
        assert!(e.to_string().contains("version manager"));
        let e = select(&req(Some("1.18.4"), None), &Catalog::pinned()).unwrap_err();
        assert_eq!(
            e,
            SelectError::NoMatch {
                tool: Tool::Elixir,
                spec: "1.18.4".into(),
                online: false
            }
        );
        assert!(e.to_string().contains("needs the network"));
        let e = select(&req(None, Some("24")), &online()).unwrap_err();
        assert!(matches!(
            e,
            SelectError::NoMatch {
                tool: Tool::Otp,
                ..
            }
        ));
        // Elixir 1.15.8 on OTP 25 exists in the table but its zip is only listed for 24-26.
        let s = select(&req(Some("1.15.8"), Some("25")), &online()).unwrap();
        assert_eq!(s.elixir_otp, 25);
    }

    #[test]
    fn otp_ordering() {
        assert_eq!(cmp_otp("28.5.0.10", "28.5.0.9"), Ordering::Greater);
        assert_eq!(cmp_otp("28.5", "28.5.0.1"), Ordering::Less);
        assert_eq!(otp_major("27.3.4.21"), Some(27));
    }
}
