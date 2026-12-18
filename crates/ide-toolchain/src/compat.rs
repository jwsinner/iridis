//! Compatibility rules between Elixir and Erlang/OTP, and what Expert supports (ADR 0383).
//!
//! Source: Elixir's "Compatibility and deprecations" page (elixir.hexdocs.pm, checked
//! 2026-12-18) for the OTP range per Elixir minor; the official `install.sh` for which
//! precompiled zip (`elixir-otp-<M>.zip`) to use on a given OTP; Expert v0.2.6's
//! installation page for Expert's floor (ADR 0050).

use std::ops::RangeInclusive;

use ide_mix::ElixirVersion;

/// One row of Elixir's compatibility table.
struct Row {
    elixir: (u32, u32),
    otp: RangeInclusive<u32>,
    /// `(otp, from_patch)`: the table's "and Erlang/OTP 26 from v1.14.5" notes.
    extra: Option<(u32, u32)>,
}

const TABLE: &[Row] = &[
    Row {
        elixir: (1, 20),
        otp: 27..=29,
        extra: None,
    },
    Row {
        elixir: (1, 19),
        otp: 26..=28,
        extra: None,
    },
    Row {
        elixir: (1, 18),
        otp: 25..=27,
        extra: None,
    },
    Row {
        elixir: (1, 17),
        otp: 25..=27,
        extra: None,
    },
    Row {
        elixir: (1, 16),
        otp: 24..=26,
        extra: None,
    },
    Row {
        elixir: (1, 15),
        otp: 24..=26,
        extra: None,
    },
    Row {
        elixir: (1, 14),
        otp: 23..=25,
        extra: Some((26, 5)),
    },
    Row {
        elixir: (1, 13),
        otp: 22..=24,
        extra: Some((25, 4)),
    },
    Row {
        elixir: (1, 12),
        otp: 22..=24,
        extra: None,
    },
    Row {
        elixir: (1, 11),
        otp: 21..=23,
        extra: Some((24, 4)),
    },
    Row {
        elixir: (1, 10),
        otp: 21..=22,
        extra: Some((23, 3)),
    },
];

/// The OTP majors Elixir `ex` supports, or `None` if the table does not know its minor
/// (older than 1.10 or newer than 1.20).
pub fn otp_range(ex: &ElixirVersion) -> Option<RangeInclusive<u32>> {
    let row = TABLE.iter().find(|r| r.elixir == ex.minor_pair())?;
    let end = match row.extra {
        Some((otp, from)) if ex.patch >= from => otp,
        _ => *row.otp.end(),
    };
    Some(*row.otp.start()..=end)
}

/// True if Elixir `ex` officially supports OTP `otp`. An Elixir minor the table does not
/// know (a newer release than this build of Iridis) is assumed to support the newest OTP
/// majors the newest known minor supports, like `install.sh` does.
pub fn supports(ex: &ElixirVersion, otp: u32) -> bool {
    match otp_range(ex) {
        Some(r) => r.contains(&otp),
        None => ex.minor_pair() > TABLE[0].elixir && TABLE[0].otp.contains(&otp),
    }
}

/// The OTP major of the precompiled Elixir zip to run on OTP `otp`: the zip built for that
/// OTP, capped at the newest OTP the Elixir minor is built for (`install.sh`'s rule:
/// 1.19 on OTP 29 would use `elixir-otp-28.zip`, which [`supports`] rejects anyway).
pub fn zip_otp(ex: &ElixirVersion, otp: u32) -> u32 {
    let newest = otp_range(ex).map_or(*TABLE[0].otp.end(), |r| *r.end());
    otp.min(newest)
}

/// Expert's own floor (v0.2.6 `pages/installation.md`): Elixir 1.15.3 on OTP 25.
pub const EXPERT_MIN_ELIXIR: (u32, u32, u32) = (1, 15, 3);
/// See [`EXPERT_MIN_ELIXIR`].
pub const EXPERT_MIN_OTP: u32 = 25;

/// Whether the pinned Expert supports this toolchain.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ExpertSupport {
    /// Supported.
    Yes,
    /// Supported with a caveat worth showing.
    Caveat(&'static str),
    /// Not supported; the reason names the floor.
    No(String),
    /// Elixir or OTP unknown.
    Unknown,
}

/// Expert's OTP 27 caveat (v0.2.6 installation page).
pub const OTP27_CAVEAT: &str = "Expert uses much more memory on OTP 27 (an ETS compression \
bug in that release); OTP 28 or 29 is recommended.";

/// Whether the pinned Expert supports Elixir `ex` on OTP `otp`.
pub fn expert_support(ex: Option<&ElixirVersion>, otp: Option<u32>) -> ExpertSupport {
    let (Some(ex), Some(otp)) = (ex, otp) else {
        return ExpertSupport::Unknown;
    };
    let (a, b, c) = EXPERT_MIN_ELIXIR;
    if (ex.major, ex.minor, ex.patch) < (a, b, c) {
        return ExpertSupport::No(format!(
            "Expert needs Elixir {a}.{b}.{c} or newer (found {ex})."
        ));
    }
    if otp < EXPERT_MIN_OTP {
        return ExpertSupport::No(format!(
            "Expert needs Erlang/OTP {EXPERT_MIN_OTP} or newer (found OTP {otp})."
        ));
    }
    if otp == 27 {
        return ExpertSupport::Caveat(OTP27_CAVEAT);
    }
    ExpertSupport::Yes
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(s: &str) -> ElixirVersion {
        ElixirVersion::parse(s).unwrap()
    }

    #[test]
    fn table_and_notes() {
        assert_eq!(otp_range(&v("1.20.5")), Some(27..=29));
        assert_eq!(otp_range(&v("1.19.0")), Some(26..=28));
        assert_eq!(otp_range(&v("1.14.4")), Some(23..=25));
        assert_eq!(otp_range(&v("1.14.5")), Some(23..=26));
        assert_eq!(otp_range(&v("1.9.0")), None);
        assert!(supports(&v("1.19.7"), 28));
        assert!(!supports(&v("1.19.7"), 29));
        assert!(!supports(&v("1.20.5"), 26));
        // A future minor: like install.sh, the newest known range.
        assert!(supports(&v("1.21.0"), 29));
        assert!(!supports(&v("1.21.0"), 26));
        assert!(!supports(&v("1.9.4"), 22));
    }

    #[test]
    fn zip_rule_matches_install_sh() {
        assert_eq!(zip_otp(&v("1.20.5"), 29), 29);
        assert_eq!(zip_otp(&v("1.20.5"), 28), 28);
        assert_eq!(zip_otp(&v("1.19.7"), 29), 28);
        assert_eq!(zip_otp(&v("1.18.4"), 28), 27);
        assert_eq!(zip_otp(&v("1.15.8"), 27), 26);
        assert_eq!(zip_otp(&v("1.21.0"), 30), 29);
    }

    #[test]
    fn expert_floor() {
        assert_eq!(
            expert_support(Some(&v("1.20.5")), Some(29)),
            ExpertSupport::Yes
        );
        assert!(matches!(
            expert_support(Some(&v("1.19.7")), Some(27)),
            ExpertSupport::Caveat(_)
        ));
        assert!(matches!(
            expert_support(Some(&v("1.15.2")), Some(26)),
            ExpertSupport::No(_)
        ));
        assert!(matches!(
            expert_support(Some(&v("1.16.0")), Some(24)),
            ExpertSupport::No(_)
        ));
        assert_eq!(expert_support(None, Some(29)), ExpertSupport::Unknown);
    }
}
