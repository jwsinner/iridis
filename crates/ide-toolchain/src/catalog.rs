//! Where each prebuilt archive comes from, how it is verified, and which versions exist
//! (ADR 0381).
//!
//! | Tool | OS | Source | Checksum (pinned, else) |
//! |---|---|---|---|
//! | OTP | Linux | `builds.hex.pm/builds/otp/<arch>/ubuntu-<rel>/OTP-<v>.tar.gz` | that directory's `builds.txt` (4th column) |
//! | OTP | macOS | `github.com/erlef/otp_builds/releases/download/OTP-<v>/otp-<target>.tar.gz` | `erlef/otp_builds` `builds/<target>.csv` |
//! | OTP | Windows | `github.com/erlang/otp/releases/download/OTP-<v>/otp_win64_<v>.zip` | GitHub's asset `digest` (release API) |
//! | Elixir | all | `github.com/elixir-lang/elixir/releases/download/v<v>/elixir-otp-<M>.zip` | the release's `<asset>.sha256sum` |
//!
//! These are exactly the URLs the official `install.sh` / `install.bat` download. The
//! archives for the supported window's tested versions (ADR 0050) are pinned here by
//! SHA-256, so the recommended install is verified against a digest shipped inside Iridis;
//! other versions are verified against the publisher's own checksum list, fetched over
//! TLS from the publisher (corruption and mirror tampering are caught; a compromised
//! publisher is not — the sigstore bundles next to each asset are the follow-up).

use std::fmt;

use ide_mix::ElixirVersion;

use crate::platform::{Arch, Platform};

/// Which tool.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Tool {
    /// Erlang/OTP.
    Otp,
    /// Elixir.
    Elixir,
}

impl fmt::Display for Tool {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Otp => "Erlang/OTP",
            Self::Elixir => "Elixir",
        })
    }
}

/// Archive format.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ArchiveKind {
    /// gzip-compressed tar, with this many leading path components removed.
    TarGz {
        /// Components to strip (`1` for builds.hex.pm's `OTP-29.2/` prefix).
        strip: usize,
    },
    /// zip, extracted as is.
    Zip,
}

/// Where the expected SHA-256 comes from when it is not pinned.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ChecksumSource {
    /// builds.hex.pm `builds.txt`: `<name> <ref> <date> <sha256>` lines.
    HexBuildsTxt {
        /// The list.
        url: String,
        /// The line's first column (`OTP-29.2`).
        name: String,
    },
    /// erlef/otp_builds CSV: `ref_name,ref,datetime,sha256,...`.
    ErlefCsv {
        /// The list.
        url: String,
        /// `ref_name` (`OTP-29.2`).
        name: String,
    },
    /// GitHub's release API: the asset's `digest` (`sha256:<hex>`).
    GithubDigest {
        /// `https://api.github.com/repos/<o>/<r>/releases/tags/<tag>`.
        api_url: String,
        /// Asset name.
        asset: String,
    },
    /// A `<hex>  <file>` sidecar next to the asset.
    Sidecar {
        /// The sidecar.
        url: String,
    },
}

impl ChecksumSource {
    /// The URL consulted.
    pub fn url(&self) -> &str {
        match self {
            Self::HexBuildsTxt { url, .. }
            | Self::ErlefCsv { url, .. }
            | Self::Sidecar { url }
            | Self::GithubDigest { api_url: url, .. } => url,
        }
    }
}

/// One downloadable archive.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Artifact {
    /// Which tool.
    pub tool: Tool,
    /// OTP full version (`29.2`) or Elixir version (`1.20.5`).
    pub version: String,
    /// For Elixir: the OTP major the zip was built for.
    pub elixir_otp: Option<u32>,
    /// Download URL.
    pub url: String,
    /// Format.
    pub archive: ArchiveKind,
    /// The digest shipped with Iridis, if this archive is pinned.
    pub pinned_sha256: Option<&'static str>,
    /// Where to read the digest otherwise.
    pub checksum: ChecksumSource,
}

impl Artifact {
    /// The archive's file name (last URL segment).
    pub fn file_name(&self) -> &str {
        self.url.rsplit('/').next().unwrap_or(&self.url)
    }
}

const HEX: &str = "https://builds.hex.pm/builds/otp";
const ERLEF: &str = "https://github.com/erlef/otp_builds/releases/download";
const ERLEF_CSV: &str = "https://raw.githubusercontent.com/erlef/otp_builds/main/builds";
const OTP_GH: &str = "https://github.com/erlang/otp/releases/download";
const OTP_API: &str = "https://api.github.com/repos/erlang/otp/releases/tags";
const ELIXIR_GH: &str = "https://github.com/elixir-lang/elixir/releases/download";
/// builds.hex.pm's Elixir list (every version and OTP variant, with SHA-256): the online
/// catalog of Elixir versions.
pub const ELIXIR_BUILDS_TXT: &str = "https://builds.hex.pm/builds/elixir/builds.txt";

/// The OTP archive for `version` on `platform`; on Linux, for the given Ubuntu build line.
pub fn otp_artifact(platform: &Platform, version: &str, ubuntu: Option<&str>) -> Artifact {
    let (url, archive, checksum) = match platform {
        Platform::Linux { arch, builds, .. } => {
            let rel = ubuntu.unwrap_or(builds[0].release);
            let dir = format!("{HEX}/{}/ubuntu-{rel}", arch.debian());
            (
                format!("{dir}/OTP-{version}.tar.gz"),
                ArchiveKind::TarGz { strip: 1 },
                ChecksumSource::HexBuildsTxt {
                    url: format!("{dir}/builds.txt"),
                    name: format!("OTP-{version}"),
                },
            )
        }
        Platform::Macos { arch } => {
            let target = macos_target(*arch);
            (
                format!("{ERLEF}/OTP-{version}/otp-{target}.tar.gz"),
                ArchiveKind::TarGz { strip: 0 },
                ChecksumSource::ErlefCsv {
                    url: format!("{ERLEF_CSV}/{target}.csv"),
                    name: format!("OTP-{version}"),
                },
            )
        }
        Platform::Windows => {
            let asset = format!("otp_win64_{version}.zip");
            (
                format!("{OTP_GH}/OTP-{version}/{asset}"),
                ArchiveKind::Zip,
                ChecksumSource::GithubDigest {
                    api_url: format!("{OTP_API}/OTP-{version}"),
                    asset,
                },
            )
        }
    };
    Artifact {
        tool: Tool::Otp,
        version: version.to_owned(),
        elixir_otp: None,
        pinned_sha256: pinned(&url),
        url,
        archive,
        checksum,
    }
}

/// The precompiled Elixir zip for `version` built on OTP `otp` (same on every OS).
pub fn elixir_artifact(version: &ElixirVersion, otp: u32) -> Artifact {
    let url = format!("{ELIXIR_GH}/v{version}/elixir-otp-{otp}.zip");
    Artifact {
        tool: Tool::Elixir,
        version: version.to_string(),
        elixir_otp: Some(otp),
        pinned_sha256: pinned(&url),
        checksum: ChecksumSource::Sidecar {
            url: format!("{url}.sha256sum"),
        },
        url,
        archive: ArchiveKind::Zip,
    }
}

/// erlef/otp_builds' target triple.
pub fn macos_target(arch: Arch) -> &'static str {
    match arch {
        Arch::X86_64 => "x86_64-apple-darwin",
        Arch::Aarch64 => "aarch64-apple-darwin",
    }
}

/// Digests shipped with Iridis: every archive of the window's tested versions (ADR 0050:
/// OTP 29.2, 28.5.0.10, 27.3.4.21; Elixir 1.20.5 and 1.19.7 per OTP), on every platform.
/// Collected 2026-12-18 from the lists in the module table; each equals GitHub's own asset
/// digest where the asset is on GitHub. A gated test re-checks them against the live lists.
pub const PINNED: &[(&str, &str)] = &[
    // builds.hex.pm, Linux.
    (
        "https://builds.hex.pm/builds/otp/amd64/ubuntu-24.04/OTP-29.2.tar.gz",
        "ae41f072f9a07336cdd921c8f53eb81c12ae8fc6d9140dd6c17703f2b51ca30b",
    ),
    (
        "https://builds.hex.pm/builds/otp/amd64/ubuntu-24.04/OTP-28.5.0.10.tar.gz",
        "bccd959650616b6b7833a3857354a0e3fc5d26d7f181a47deb8edf2ff69f8f3a",
    ),
    (
        "https://builds.hex.pm/builds/otp/amd64/ubuntu-24.04/OTP-27.3.4.21.tar.gz",
        "da3b1eb484a6479744893d38409616831f6e99f6755aee392c15c7481d53085a",
    ),
    (
        "https://builds.hex.pm/builds/otp/amd64/ubuntu-22.04/OTP-29.2.tar.gz",
        "903bfd16b09b1e37eab92b22d838672fd07f1c7ea859dece4146f0b3e408894c",
    ),
    (
        "https://builds.hex.pm/builds/otp/amd64/ubuntu-22.04/OTP-28.5.0.10.tar.gz",
        "86f4f4999e4dc7a655fa09055818f75bdb84457b469cfbf2e038c526d312aa66",
    ),
    (
        "https://builds.hex.pm/builds/otp/amd64/ubuntu-22.04/OTP-27.3.4.21.tar.gz",
        "f7832345b0d96a34c9ec4b353ce0975cf499869c36f4d63c2d069a499813abd7",
    ),
    (
        "https://builds.hex.pm/builds/otp/arm64/ubuntu-24.04/OTP-29.2.tar.gz",
        "37cac958c6e82708d08018d0a5915a18b41367c8b8791976ff69a1d91a16371d",
    ),
    (
        "https://builds.hex.pm/builds/otp/arm64/ubuntu-24.04/OTP-28.5.0.10.tar.gz",
        "14eabc660890690d4959efcc6fb77fb3a0917ad38324693f92cec6b4bee50f85",
    ),
    (
        "https://builds.hex.pm/builds/otp/arm64/ubuntu-24.04/OTP-27.3.4.21.tar.gz",
        "919e3fd490626699b88f6a25e6cd3e17e38cf81a4780c3202a1613a54cb4a3e2",
    ),
    (
        "https://builds.hex.pm/builds/otp/arm64/ubuntu-22.04/OTP-29.2.tar.gz",
        "a8126b81fb8254f2c2283e56a442b4a132941583ffa25201472d3e4e152eb283",
    ),
    (
        "https://builds.hex.pm/builds/otp/arm64/ubuntu-22.04/OTP-28.5.0.10.tar.gz",
        "0c1ead26c3eab1af4ab9a1c9db254a5a52a4fbd15d49177e0d74f987900db764",
    ),
    (
        "https://builds.hex.pm/builds/otp/arm64/ubuntu-22.04/OTP-27.3.4.21.tar.gz",
        "f4057d0dfa13f006c390683c6243e70b6317ab462d4b2e7c0569fc65ee278ee5",
    ),
    // erlef/otp_builds, macOS.
    (
        "https://github.com/erlef/otp_builds/releases/download/OTP-29.2/otp-aarch64-apple-darwin.tar.gz",
        "f9fce77979a54aac1e0a8a7b95c1fa4c2d2e54b4151901dec811b5998384efbb",
    ),
    (
        "https://github.com/erlef/otp_builds/releases/download/OTP-28.5.0.10/otp-aarch64-apple-darwin.tar.gz",
        "2cf7836cf2bc4d4e691295d46121033696bf371205a30cb4d5a8ef13b5331d75",
    ),
    (
        "https://github.com/erlef/otp_builds/releases/download/OTP-27.3.4.21/otp-aarch64-apple-darwin.tar.gz",
        "06e3c3df91b7663424014b17d0dc12ce8a2650f0fab57799d9a01be5a58281f2",
    ),
    (
        "https://github.com/erlef/otp_builds/releases/download/OTP-29.2/otp-x86_64-apple-darwin.tar.gz",
        "9c2eb443a401e644b14d99d61af9bf3b41fb7807876c9a66d4954c32ff9f993d",
    ),
    (
        "https://github.com/erlef/otp_builds/releases/download/OTP-28.5.0.10/otp-x86_64-apple-darwin.tar.gz",
        "2594fed4e6ece26d97fe5299b7e4c859fdd87b88a854bdda822c963bb5ee39d6",
    ),
    (
        "https://github.com/erlef/otp_builds/releases/download/OTP-27.3.4.21/otp-x86_64-apple-darwin.tar.gz",
        "62da33f7062d0b353529cb498577cf1d563bed81a797147c76cf49ad9be4ab15",
    ),
    // erlang/otp, Windows.
    (
        "https://github.com/erlang/otp/releases/download/OTP-29.2/otp_win64_29.2.zip",
        "828c45b311888da7dc51bec2ec0054e5e391eaaa119a5a9dc53a769bc977a8b9",
    ),
    (
        "https://github.com/erlang/otp/releases/download/OTP-28.5.0.10/otp_win64_28.5.0.10.zip",
        "efbd81d313d6897fcc902e2deef856d61033ff8ab6a5165211249b6a7c36cec2",
    ),
    (
        "https://github.com/erlang/otp/releases/download/OTP-27.3.4.21/otp_win64_27.3.4.21.zip",
        "2859708c815e52ef8365da50925a97861286d6de0849c243b50f36e2cd85bd93",
    ),
    // elixir-lang/elixir, every OS.
    (
        "https://github.com/elixir-lang/elixir/releases/download/v1.20.5/elixir-otp-29.zip",
        "f424d6f0bb710a1d4898f2645d8ad6cab3f5eab8d71848c0dda2579d3a8e8a06",
    ),
    (
        "https://github.com/elixir-lang/elixir/releases/download/v1.20.5/elixir-otp-28.zip",
        "47720f3b11a66bbebeeabb4af045c35084b3f9544bb82d9e67d78d3f77e45c09",
    ),
    (
        "https://github.com/elixir-lang/elixir/releases/download/v1.20.5/elixir-otp-27.zip",
        "d059cfde1f16618d4c651f02dc5c5387f0b8c66e088489849660688ff315e98e",
    ),
    (
        "https://github.com/elixir-lang/elixir/releases/download/v1.19.7/elixir-otp-28.zip",
        "3e76be45d819bc65f238c308ad29bcc91e06effeb6508a92f57dd65f48371e5c",
    ),
    (
        "https://github.com/elixir-lang/elixir/releases/download/v1.19.7/elixir-otp-27.zip",
        "b0b714f6c2d402134611166c7859226ca061f932479d5a8e50d0563f5c829fe0",
    ),
    (
        "https://github.com/elixir-lang/elixir/releases/download/v1.19.7/elixir-otp-26.zip",
        "6ec6ab60fddabd29cee20135c9dfde5a6c96d145999fef2ad11cf472a603fef1",
    ),
];

/// The pinned digest for `url`, if any.
pub fn pinned(url: &str) -> Option<&'static str> {
    PINNED.iter().find(|(u, _)| *u == url).map(|(_, s)| *s)
}

/// OTP versions with pinned archives on every platform, newest first.
pub const PINNED_OTP: &[&str] = &["29.2", "28.5.0.10", "27.3.4.21"];
/// Elixir versions with pinned zips, newest first, with the OTP majors pinned for each.
pub const PINNED_ELIXIR: &[(&str, &[u32])] =
    &[("1.20.5", &[29, 28, 27]), ("1.19.7", &[28, 27, 26])];

/// Versions known to exist, for selection.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Catalog {
    /// OTP full versions (stable releases), any order.
    pub otp: Vec<String>,
    /// Elixir versions with the OTP majors a zip exists for.
    pub elixir: Vec<(ElixirVersion, Vec<u32>)>,
    /// True if this came from the publishers' lists (network), false for the pinned set.
    pub online: bool,
}

impl Catalog {
    /// The versions pinned in this build (no network).
    pub fn pinned() -> Self {
        Self {
            otp: PINNED_OTP.iter().map(|s| (*s).to_owned()).collect(),
            elixir: PINNED_ELIXIR
                .iter()
                .filter_map(|(v, o)| Some((ElixirVersion::parse(v)?, o.to_vec())))
                .collect(),
            online: false,
        }
    }

    /// The OTP majors an Elixir zip exists for, if the version is known.
    pub fn elixir_otps(&self, v: &ElixirVersion) -> Option<&[u32]> {
        self.elixir
            .iter()
            .find(|(x, _)| x == v)
            .map(|(_, o)| o.as_slice())
    }

    /// Adds the entries of `other` that are not here yet.
    pub fn merge(&mut self, other: Catalog) {
        for o in other.otp {
            if !self.otp.contains(&o) {
                self.otp.push(o);
            }
        }
        for (v, otps) in other.elixir {
            match self.elixir.iter_mut().find(|(x, _)| *x == v) {
                Some((_, mine)) => {
                    for o in otps {
                        if !mine.contains(&o) {
                            mine.push(o);
                        }
                    }
                }
                None => self.elixir.push((v, otps)),
            }
        }
        self.online |= other.online;
    }
}

/// The publishers' version lists for `platform` (network; only after the user asked to
/// install a version the pinned set lacks). Elixir: builds.hex.pm's Elixir list (the same
/// releases as GitHub's). OTP: the platform's own list (builds.hex.pm per Ubuntu build line
/// on Linux, erlef/otp_builds on macOS); on Windows, builds.hex.pm's Ubuntu 24.04 list
/// stands in for the release list (erlang/otp publishes a Windows zip for every release),
/// and the digest is still GitHub's per release.
pub fn fetch_online(
    f: &dyn crate::net::Fetcher,
    platform: &Platform,
) -> Result<Catalog, crate::net::FetchError> {
    const MAX: u64 = 8 << 20;
    let elixir = parse_elixir_list(&crate::net::get_text(f, ELIXIR_BUILDS_TXT, MAX)?);
    let mut otp = Vec::new();
    match platform {
        Platform::Linux { arch, builds, .. } => {
            for b in builds {
                let url = format!("{HEX}/{}/ubuntu-{}/builds.txt", arch.debian(), b.release);
                for v in parse_otp_list(&crate::net::get_text(f, &url, MAX)?) {
                    if !otp.contains(&v) {
                        otp.push(v);
                    }
                }
            }
        }
        Platform::Macos { arch } => {
            let url = format!("{ERLEF_CSV}/{}.csv", macos_target(*arch));
            otp = parse_otp_list(&crate::net::get_text(f, &url, MAX)?);
        }
        Platform::Windows => {
            let url = format!("{HEX}/amd64/ubuntu-24.04/builds.txt");
            otp = parse_otp_list(&crate::net::get_text(f, &url, MAX)?);
        }
    }
    Ok(Catalog {
        otp,
        elixir,
        online: true,
    })
}

/// OTP versions in a builds.hex.pm `builds.txt` or an erlef CSV: stable `OTP-x.y[.z…]`
/// entries only (no `master`, `maint-*`, release candidates).
pub fn parse_otp_list(text: &str) -> Vec<String> {
    text.lines()
        .filter_map(|l| {
            let name = l.split([' ', ',']).next()?;
            let v = name.strip_prefix("OTP-")?;
            v.bytes()
                .all(|b| b.is_ascii_digit() || b == b'.')
                .then(|| v.to_owned())
        })
        .collect()
}

/// Elixir versions in builds.hex.pm's `builds/elixir/builds.txt`: `v1.20.5-otp-29` lines
/// (stable releases only; branch builds and release candidates are skipped).
pub fn parse_elixir_list(text: &str) -> Vec<(ElixirVersion, Vec<u32>)> {
    let mut out: Vec<(ElixirVersion, Vec<u32>)> = Vec::new();
    for l in text.lines() {
        let Some(name) = l.split(' ').next() else {
            continue;
        };
        let Some((v, otp)) = name.split_once("-otp-") else {
            continue;
        };
        let (Some(v), Ok(otp)) = (ElixirVersion::parse(v), otp.parse::<u32>()) else {
            continue;
        };
        if !v.is_stable() {
            continue;
        }
        match out.iter_mut().find(|(x, _)| *x == v) {
            Some((_, o)) => o.push(otp),
            None => out.push((v, vec![otp])),
        }
    }
    out
}

/// The digest for `name` in a `builds.txt` (4th column) or erlef CSV (4th field).
pub fn digest_in_list(text: &str, name: &str) -> Option<String> {
    text.lines().find_map(|l| {
        let mut f = l.split([' ', ',']).filter(|s| !s.is_empty());
        (f.next()? == name).then_some(())?;
        let sha = f.nth(2)?;
        is_sha256(sha).then(|| sha.to_ascii_lowercase())
    })
}

/// The digest in a `<hex>  <file>` sidecar.
pub fn digest_in_sidecar(text: &str) -> Option<String> {
    let sha = text.split_whitespace().next()?;
    is_sha256(sha).then(|| sha.to_ascii_lowercase())
}

/// The `digest` of asset `name` in a GitHub release API response.
pub fn digest_in_github_release(json: &str, name: &str) -> Option<String> {
    #[derive(serde::Deserialize)]
    struct Release {
        assets: Vec<Asset>,
    }
    #[derive(serde::Deserialize)]
    struct Asset {
        name: String,
        digest: Option<String>,
    }
    let r: Release = serde_json::from_str(json).ok()?;
    let d = r.assets.into_iter().find(|a| a.name == name)?.digest?;
    let sha = d.strip_prefix("sha256:")?;
    is_sha256(sha).then(|| sha.to_ascii_lowercase())
}

fn is_sha256(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn linux() -> Platform {
        crate::platform::linux(
            Arch::X86_64,
            crate::platform::Libc::Glibc(2, 39),
            "ID=ubuntu",
        )
        .unwrap()
    }

    #[test]
    fn urls_match_the_official_scripts() {
        let a = otp_artifact(&linux(), "29.2", None);
        assert_eq!(
            a.url,
            "https://builds.hex.pm/builds/otp/amd64/ubuntu-24.04/OTP-29.2.tar.gz"
        );
        assert_eq!(a.archive, ArchiveKind::TarGz { strip: 1 });
        assert!(a.pinned_sha256.is_some());
        let a = otp_artifact(
            &Platform::Macos {
                arch: Arch::Aarch64,
            },
            "28.5.0.10",
            None,
        );
        assert_eq!(
            a.url,
            "https://github.com/erlef/otp_builds/releases/download/OTP-28.5.0.10/otp-aarch64-apple-darwin.tar.gz"
        );
        assert_eq!(a.archive, ArchiveKind::TarGz { strip: 0 });
        assert!(a.pinned_sha256.is_some());
        let a = otp_artifact(&Platform::Windows, "27.3.4.21", None);
        assert_eq!(a.file_name(), "otp_win64_27.3.4.21.zip");
        assert!(a.pinned_sha256.is_some());
        let a = otp_artifact(&Platform::Windows, "26.2.5.9", None);
        assert_eq!(a.pinned_sha256, None);
        assert_eq!(
            a.checksum.url(),
            "https://api.github.com/repos/erlang/otp/releases/tags/OTP-26.2.5.9"
        );
        let e = elixir_artifact(&ElixirVersion::parse("1.20.5").unwrap(), 29);
        assert_eq!(
            e.url,
            "https://github.com/elixir-lang/elixir/releases/download/v1.20.5/elixir-otp-29.zip"
        );
        assert!(e.pinned_sha256.is_some());
    }

    /// Every pinned version has a pinned archive on every platform.
    #[test]
    fn pins_cover_every_platform() {
        let platforms = [
            linux(),
            crate::platform::linux(Arch::Aarch64, crate::platform::Libc::Glibc(2, 35), "").unwrap(),
            Platform::Macos {
                arch: Arch::Aarch64,
            },
            Platform::Macos { arch: Arch::X86_64 },
            Platform::Windows,
        ];
        for p in &platforms {
            for v in PINNED_OTP {
                assert!(
                    otp_artifact(p, v, None).pinned_sha256.is_some(),
                    "{p:?} {v}"
                );
            }
        }
        for (v, otps) in PINNED_ELIXIR {
            for o in *otps {
                let a = elixir_artifact(&ElixirVersion::parse(v).unwrap(), *o);
                assert!(a.pinned_sha256.is_some(), "{v} {o}");
            }
        }
        for (u, s) in PINNED {
            assert!(is_sha256(s), "{u}");
        }
    }

    /// The pinned set covers the window's tested versions (ADR 0050).
    #[test]
    fn pins_cover_the_window() {
        let c = Catalog::pinned();
        for cell in ide_mix::WINDOW {
            let ok = c
                .elixir
                .iter()
                .any(|(v, otps)| v.minor_pair() == cell.elixir && otps.contains(&cell.otp))
                && c.otp
                    .iter()
                    .any(|o| o.split('.').next() == Some(&cell.otp.to_string()));
            assert!(ok, "{cell}");
        }
    }

    #[test]
    fn parses_publisher_lists() {
        let builds = "OTP-24.3.4 0863bd 2024-04-26T03:41:09Z\n\
            OTP-29.2 4a1181 2026-12-09T11:22:00Z AE41F072F9A07336CDD921C8F53EB81C12AE8FC6D9140DD6C17703F2B51CA30B\n\
            master 123 2026-12-18T00:00:00Z ae41f072f9a07336cdd921c8f53eb81c12ae8fc6d9140dd6c17703f2b51ca30b\n\
            OTP-29.0-rc1 1 2 3\n";
        assert_eq!(parse_otp_list(builds), vec!["24.3.4", "29.2"]);
        assert_eq!(
            digest_in_list(builds, "OTP-29.2").as_deref(),
            Some("ae41f072f9a07336cdd921c8f53eb81c12ae8fc6d9140dd6c17703f2b51ca30b")
        );
        assert_eq!(digest_in_list(builds, "OTP-24.3.4"), None);
        let csv = "ref_name,ref,datetime,sha256,openssl,wxwidgets\n\
            OTP-29.2,099a52,2026-12-09T11:42:16Z,f9fce77979a54aac1e0a8a7b95c1fa4c2d2e54b4151901dec811b5998384efbb,openssl-3.5.8,wx\n";
        assert_eq!(parse_otp_list(csv), vec!["29.2"]);
        assert!(
            digest_in_list(csv, "OTP-29.2")
                .unwrap()
                .starts_with("f9fce7")
        );
        let ex = "v1.20.5 4a28 2026 d059\nv1.20.5-otp-29 4a28 2026 f424\nv1.20.5-otp-28 x y z\n\
            v1.21.0-rc.0-otp-29 a b c\nmain-otp-29 a b c\nv1.19.7-otp-28 a b c\n";
        let l = parse_elixir_list(ex);
        assert_eq!(l.len(), 2);
        assert_eq!(l[0].1, vec![29, 28]);
        assert_eq!(
            digest_in_sidecar("f424d6f0bb710a1d4898f2645d8ad6cab3f5eab8d71848c0dda2579d3a8e8a06  elixir-otp-29.zip\n").as_deref(),
            Some("f424d6f0bb710a1d4898f2645d8ad6cab3f5eab8d71848c0dda2579d3a8e8a06")
        );
        assert_eq!(digest_in_sidecar("<html>"), None);
        let gh = r#"{"assets":[{"name":"otp_win64_29.2.exe","digest":"sha256:2574683369508d2b8fa2218ae7cd884b4214c115d9ab0b23f5758eeb41009da7"},
            {"name":"otp_win64_29.2.zip","digest":"sha256:828c45b311888da7dc51bec2ec0054e5e391eaaa119a5a9dc53a769bc977a8b9"},
            {"name":"old.zip","digest":null}]}"#;
        assert!(
            digest_in_github_release(gh, "otp_win64_29.2.zip")
                .unwrap()
                .starts_with("828c45")
        );
        assert_eq!(digest_in_github_release(gh, "old.zip"), None);
    }
}
