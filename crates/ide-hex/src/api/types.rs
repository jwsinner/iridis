//! Hex API data as the IDE uses it. Field names follow hex.pm's JSON (`/api/packages`,
//! `/api/packages/:name`, `/api/packages/:name/releases/:version`); unknown fields are
//! ignored and every field is optional or defaulted, so missing metadata stays missing
//! (W12 step 3: "labeled, not invented"). Personal data (owners' and publishers' e-mail
//! addresses) is never deserialized.

use std::collections::BTreeMap;

use serde::Deserialize;

use crate::version::Version;

/// Download counts (information, not a quality signal: W12 step 3).
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq)]
pub struct Downloads {
    /// All time.
    pub all: Option<u64>,
    /// Last 90 days.
    pub recent: Option<u64>,
    /// Last 7 days.
    pub week: Option<u64>,
    /// Yesterday.
    pub day: Option<u64>,
}

/// Why a release was retired.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq)]
pub struct Retirement {
    /// `other`, `invalid`, `security`, `deprecated`, `renamed`.
    #[serde(default)]
    pub reason: String,
    /// The maintainer's message.
    pub message: Option<String>,
}

/// A release as listed in a package.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq)]
pub struct ReleaseRef {
    /// The version string.
    pub version: String,
    /// Whether docs were published (HexDocs has this version).
    #[serde(default)]
    pub has_docs: bool,
    /// Publication time, RFC 3339 as hex.pm sends it.
    pub inserted_at: Option<String>,
}

impl ReleaseRef {
    /// The parsed version, if valid.
    pub fn parsed(&self) -> Option<Version> {
        Version::parse(&self.version).ok()
    }
}

/// Package metadata from `mix.exs` `package/0`.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq)]
pub struct PackageMeta {
    /// Description.
    pub description: Option<String>,
    /// SPDX licence identifiers as published.
    #[serde(default)]
    pub licenses: Vec<String>,
    /// Links (`GitHub` → URL), sorted by name.
    #[serde(default)]
    pub links: BTreeMap<String, String>,
}

/// The dependency snippets hex.pm offers.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq)]
pub struct Configs {
    /// The `mix.exs` tuple (`{:jason, "~> 1.4"}`).
    #[serde(rename = "mix.exs")]
    pub mix: Option<String>,
}

/// A package (search result or package detail).
///
/// Invariant: `releases` are in hex.pm's order (newest version first).
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq)]
pub struct Package {
    /// Package name.
    pub name: String,
    /// Repository (`hexpm` for public packages).
    #[serde(default)]
    pub repository: String,
    /// hex.pm page.
    pub html_url: Option<String>,
    /// HexDocs root for the package (`None` if no release has docs).
    pub docs_html_url: Option<String>,
    /// Newest version, pre-releases included.
    pub latest_version: Option<String>,
    /// Newest stable version.
    pub latest_stable_version: Option<String>,
    /// Metadata.
    #[serde(default)]
    pub meta: PackageMeta,
    /// Downloads.
    #[serde(default)]
    pub downloads: Downloads,
    /// Releases, newest first.
    #[serde(default)]
    pub releases: Vec<ReleaseRef>,
    /// Retired releases by version.
    #[serde(default)]
    pub retirements: BTreeMap<String, Retirement>,
    /// Snippets (for the latest stable release).
    #[serde(default)]
    pub configs: Configs,
    /// First publication.
    pub inserted_at: Option<String>,
    /// Last update.
    pub updated_at: Option<String>,
}

impl Package {
    /// Whether `version` is retired.
    pub fn retirement(&self, version: &str) -> Option<&Retirement> {
        self.retirements.get(version)
    }

    /// The release to propose (W12 steps 4–5): the highest version that is not retired,
    /// stable unless `include_pre`. `None` when every candidate is retired (the UI then
    /// asks the user to pick one explicitly).
    pub fn default_release(&self, include_pre: bool) -> Option<&ReleaseRef> {
        self.releases
            .iter()
            .filter(|r| !self.retirements.contains_key(&r.version))
            .filter_map(|r| r.parsed().map(|v| (v, r)))
            .filter(|(v, _)| include_pre || !v.is_prerelease())
            .max_by(|a, b| a.0.cmp(&b.0))
            .map(|(_, r)| r)
    }
}

/// A dependency of a release.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq)]
pub struct ReleaseRequirement {
    /// OTP app name.
    pub app: Option<String>,
    /// Requirement.
    pub requirement: Option<String>,
    /// Optional dependency.
    #[serde(default)]
    pub optional: bool,
}

/// Release metadata.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq)]
pub struct ReleaseMeta {
    /// The OTP application name when it differs from the package (`hex:` in the tuple).
    pub app: Option<String>,
    /// The Elixir requirement it declares.
    pub elixir: Option<String>,
    /// `mix`, `rebar3`, `make`.
    #[serde(default)]
    pub build_tools: Vec<String>,
}

/// One release in detail.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq)]
pub struct Release {
    /// Version.
    pub version: String,
    /// Docs published.
    #[serde(default)]
    pub has_docs: bool,
    /// Version-specific HexDocs URL from hex.pm (`None` without docs).
    pub docs_html_url: Option<String>,
    /// hex.pm page of the release.
    pub html_url: Option<String>,
    /// Publication time.
    pub inserted_at: Option<String>,
    /// Retirement, if retired.
    pub retirement: Option<Retirement>,
    /// Its dependencies by package name.
    #[serde(default)]
    pub requirements: BTreeMap<String, ReleaseRequirement>,
    /// Metadata.
    #[serde(default)]
    pub meta: ReleaseMeta,
    /// Downloads of this release.
    pub downloads: Option<u64>,
    /// Outer checksum.
    pub checksum: Option<String>,
    /// Snippets for this release.
    #[serde(default)]
    pub configs: Configs,
}

/// One page of search results.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SearchResults {
    /// The query as sent.
    pub query: String,
    /// The 1-based page.
    pub page: u32,
    /// Packages: exact name match first, then names starting with the query, then the
    /// rest in hex.pm's order (recent downloads).
    pub packages: Vec<Package>,
    /// A full page came back: there may be more.
    pub may_have_more: bool,
}
