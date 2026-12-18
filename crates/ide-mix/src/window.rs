//! The supported toolchain window (spec §2.4) and the pinned Expert release (§8.3).
//!
//! The constants here are the runtime copy of `capabilities/matrix.toml` (`cells`,
//! `[expert]`); a unit test fails if the two disagree. Changing the window is a recorded
//! decision (ADR 0050), never a side effect.

use std::fmt;

use crate::version::ElixirVersion;

/// One supported cell: an Elixir minor on an OTP major.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Cell {
    /// Elixir `(major, minor)`.
    pub elixir: (u32, u32),
    /// OTP major release.
    pub otp: u32,
}

impl Cell {
    /// The cell's ID as used in `capabilities/matrix.toml`: `elixir-1.20/otp-29`.
    pub fn id(&self) -> String {
        self.to_string()
    }
}

impl fmt::Display for Cell {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "elixir-{}.{}/otp-{}",
            self.elixir.0, self.elixir.1, self.otp
        )
    }
}

/// The supported cells, newest first: Elixir N = 1.20 and N−1 = 1.19 (1.21 is at rc.0), each
/// with the two newest OTP majors its compatibility table lists (1.20: 27–29, 1.19: 26–28).
/// Any patch release of the minor and any release of the OTP major is in the window.
pub const WINDOW: &[Cell] = &[
    Cell {
        elixir: (1, 20),
        otp: 29,
    },
    Cell {
        elixir: (1, 20),
        otp: 28,
    },
    Cell {
        elixir: (1, 19),
        otp: 28,
    },
    Cell {
        elixir: (1, 19),
        otp: 27,
    },
];

/// Where a toolchain falls relative to [`WINDOW`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WindowStatus {
    /// In the window: full feature set.
    Inside(Cell),
    /// Outside the window: the project opens in fallback mode (spec §2.4).
    Outside {
        /// User-facing reason, e.g. "Elixir 1.18 is older than the supported window".
        reason: String,
    },
    /// Not enough is known (Elixir or OTP not resolved).
    Unknown,
}

impl WindowStatus {
    /// True for [`WindowStatus::Inside`].
    pub fn is_inside(&self) -> bool {
        matches!(self, Self::Inside(_))
    }
}

/// What fallback mode means, for messages (spec §2.4).
pub const FALLBACK_NOTE: &str = "The project opens in fallback mode: editing, the structural \
index, search, the terminal and Git work; language intelligence, tests and runtime features \
are unavailable.";

fn list_minors() -> String {
    let mut minors: Vec<(u32, u32)> = WINDOW.iter().map(|c| c.elixir).collect();
    minors.dedup();
    minors
        .iter()
        .map(|(a, b)| format!("{a}.{b}"))
        .collect::<Vec<_>>()
        .join(" and ")
}

/// Classifies an Elixir version on an OTP major.
pub fn classify(elixir: Option<&ElixirVersion>, otp_major: Option<u32>) -> WindowStatus {
    let (Some(ex), Some(otp)) = (elixir, otp_major) else {
        return WindowStatus::Unknown;
    };
    if !ex.is_stable() {
        return WindowStatus::Outside {
            reason: format!(
                "Elixir {ex} is a pre-release; supported are the stable Elixir {} releases.",
                list_minors()
            ),
        };
    }
    let pair = ex.minor_pair();
    let otps: Vec<u32> = WINDOW
        .iter()
        .filter(|c| c.elixir == pair)
        .map(|c| c.otp)
        .collect();
    if otps.is_empty() {
        let newest = WINDOW.iter().map(|c| c.elixir).max().unwrap_or((0, 0));
        let rel = if pair > newest { "newer" } else { "older" };
        return WindowStatus::Outside {
            reason: format!(
                "Elixir {}.{} is {rel} than the supported window (Elixir {}).",
                pair.0,
                pair.1,
                list_minors()
            ),
        };
    }
    if let Some(cell) = WINDOW.iter().find(|c| c.elixir == pair && c.otp == otp) {
        return WindowStatus::Inside(*cell);
    }
    let supported = otps
        .iter()
        .map(|o| format!("OTP {o}"))
        .collect::<Vec<_>>()
        .join(" or ");
    WindowStatus::Outside {
        reason: format!(
            "Elixir {}.{} on OTP {otp} is outside the supported window; Elixir {}.{} is \
             supported on {supported}.",
            pair.0, pair.1, pair.0, pair.1
        ),
    }
}

/// One downloadable Expert binary.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ExpertAsset {
    /// Platform key: `linux-x86_64`, `linux-aarch64`, `macos-aarch64`, `macos-x86_64`,
    /// `windows-x86_64`.
    pub platform: &'static str,
    /// Release asset file name.
    pub file: &'static str,
    /// Lowercase hex SHA-256 of the asset (from the release's `expert_checksums.txt`, equal to
    /// GitHub's asset digest).
    pub sha256: &'static str,
}

/// The pinned Expert release (spec §8.3). Downloaded at runtime by A-09, never bundled.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ExpertPin {
    /// Release version without the `v` (`0.2.6`).
    pub version: &'static str,
    /// Base URL of the release assets; append [`ExpertAsset::file`].
    pub download_base: &'static str,
    /// One self-contained binary (Burrito) per platform.
    pub assets: &'static [ExpertAsset],
}

impl ExpertPin {
    /// The asset for `platform` (see [`ExpertAsset::platform`]), if Expert ships one.
    pub fn asset(&self, platform: &str) -> Option<&'static ExpertAsset> {
        self.assets.iter().find(|a| a.platform == platform)
    }

    /// The asset for the platform this binary was compiled for.
    pub fn current_asset(&self) -> Option<&'static ExpertAsset> {
        self.asset(current_platform()?)
    }
}

/// Platform key of this build (`linux-x86_64`, ...), if it is one Iridis targets.
pub fn current_platform() -> Option<&'static str> {
    Some(match (std::env::consts::OS, std::env::consts::ARCH) {
        ("linux", "x86_64") => "linux-x86_64",
        ("linux", "aarch64") => "linux-aarch64",
        ("macos", "aarch64") => "macos-aarch64",
        ("macos", "x86_64") => "macos-x86_64",
        ("windows", "x86_64") => "windows-x86_64",
        _ => return None,
    })
}

/// Expert v0.2.6 (2026-12-08). Claims Elixir ≥ 1.15.3 on OTP ≥ 25 and builds its engine with
/// the project's own toolchain; its CI runs 1.20/OTP 29 and 1.19/OTP 28. See ADR 0050.
pub const EXPERT: ExpertPin = ExpertPin {
    version: "0.2.6",
    download_base: "https://github.com/expert-lsp/expert/releases/download/v0.2.6/",
    assets: &[
        ExpertAsset {
            platform: "linux-x86_64",
            file: "expert_linux_amd64",
            sha256: "e06c0c4b482582150475413cc2bd0a1bb3f2f1ec7b9a19cdda560d7b35f5e559",
        },
        ExpertAsset {
            platform: "linux-aarch64",
            file: "expert_linux_arm64",
            sha256: "862a89d360bbb158d0e4454f1c46ca95496ce586a54b53eeae313826bb2a5f6f",
        },
        ExpertAsset {
            platform: "macos-aarch64",
            file: "expert_darwin_arm64",
            sha256: "df24bea6db68faee57b049bf881300a9481470b5f00134c28382a2cef4707edd",
        },
        ExpertAsset {
            platform: "macos-x86_64",
            file: "expert_darwin_amd64",
            sha256: "9286116b7a5832f0610c1c13f9dfbc8d9768e209a4c28238c09c8ebbe4275ac0",
        },
        ExpertAsset {
            platform: "windows-x86_64",
            file: "expert_windows_amd64.exe",
            sha256: "f5f47a4df091d94eb4e45dfa72b8574de624a1a00882651731252c174f799c87",
        },
    ],
};

#[cfg(test)]
mod tests {
    use super::*;

    fn v(s: &str) -> ElixirVersion {
        ElixirVersion::parse(s).unwrap()
    }

    #[test]
    fn classifies_cells() {
        assert_eq!(
            classify(Some(&v("1.20.5")), Some(29)),
            WindowStatus::Inside(WINDOW[0])
        );
        assert!(classify(Some(&v("1.19.0")), Some(27)).is_inside());
        assert_eq!(classify(None, Some(29)), WindowStatus::Unknown);
        let WindowStatus::Outside { reason } = classify(Some(&v("1.18.4")), Some(27)) else {
            panic!()
        };
        assert!(reason.contains("1.18 is older"), "{reason}");
        let WindowStatus::Outside { reason } = classify(Some(&v("1.19.7")), Some(26)) else {
            panic!()
        };
        assert!(reason.contains("OTP 28 or OTP 27"), "{reason}");
        let WindowStatus::Outside { reason } = classify(Some(&v("1.21.0-rc.0")), Some(29)) else {
            panic!()
        };
        assert!(reason.contains("pre-release"), "{reason}");
        let WindowStatus::Outside { reason } = classify(Some(&v("1.22.0")), Some(29)) else {
            panic!()
        };
        assert!(reason.contains("newer"), "{reason}");
    }

    /// The constants must match `capabilities/matrix.toml` (the checked-in source of truth).
    #[test]
    fn matches_capability_matrix() {
        let path = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../capabilities/matrix.toml"
        );
        let text = std::fs::read_to_string(path).unwrap();
        let m: toml::Table = text.parse().unwrap();
        let cells: Vec<&str> = m["cells"]
            .as_array()
            .unwrap()
            .iter()
            .map(|c| c.as_str().unwrap())
            .collect();
        let ours: Vec<String> = WINDOW.iter().map(Cell::id).collect();
        assert_eq!(
            cells, ours,
            "WINDOW differs from capabilities/matrix.toml cells"
        );

        let ex = m["expert"].as_table().unwrap();
        assert_eq!(ex["version"].as_str(), Some(EXPERT.version));
        assert_eq!(ex["download_base"].as_str(), Some(EXPERT.download_base));
        let assets = ex["assets"].as_table().unwrap();
        assert_eq!(assets.len(), EXPERT.assets.len());
        for a in EXPERT.assets {
            let t = assets[a.platform].as_table().unwrap();
            assert_eq!(t["file"].as_str(), Some(a.file), "{}", a.platform);
            assert_eq!(t["sha256"].as_str(), Some(a.sha256), "{}", a.platform);
        }
    }

    #[test]
    fn expert_assets() {
        assert!(
            EXPERT
                .asset("windows-x86_64")
                .unwrap()
                .file
                .ends_with(".exe")
        );
        assert!(EXPERT.asset("windows-aarch64").is_none());
        for a in EXPERT.assets {
            assert_eq!(a.sha256.len(), 64);
        }
    }
}
