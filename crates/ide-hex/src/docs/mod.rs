//! Documentation (PK-01, PK-03; ADR 0234): version-specific HexDocs URLs (opened by the
//! GUI in the system browser), installed-dependency docs read with `Code.fetch_docs` in
//! trusted projects, and the sanitized Markdown model both render through.

mod installed;
mod markdown;

pub use installed::{
    DocEntry, DocText, DocsError, InstalledDocs, InstalledDocsRequest, ModuleDocs, ebin_dir,
    fetch_installed_docs,
};
pub use markdown::{Block, Inline, SanitizedDoc, safe_url, sanitize};

use crate::api::Package;

/// Names the HexDocs CDN routes to other services; packages with these names (and names
/// that are not valid hostnames) are served from the apex (`hexdocs.pm/<name>/`).
const RESERVED_SUBDOMAINS: [&str; 8] = [
    "api", "assets", "docs", "preview", "search", "staging", "stats", "static",
];

/// The HexDocs URL of a public package, version-specific when `version` is given
/// (`https://jason.hexdocs.pm/1.4.5/`).
///
/// Mirrors hexpm's `Hexpm.Utils.docs_html_url/3` for the public repository (Apache-2.0):
/// `<name>.hexdocs.pm` with `_` mapped to `-`, except reserved or non-hostname names,
/// which use `hexdocs.pm/<name>/`. Prefer hex.pm's own `docs_html_url` when a release
/// was fetched ([`release_docs_url`]); this is the offline construction (installed
/// dependencies, PK-03).
pub fn hexdocs_url(package: &str, version: Option<&str>) -> String {
    let v = version.map(|v| format!("{v}/")).unwrap_or_default();
    let b = package.as_bytes();
    let subdomain = !RESERVED_SUBDOMAINS.contains(&package)
        && b.first().is_some_and(u8::is_ascii_lowercase)
        && b.iter()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || *c == b'_');
    if subdomain {
        format!("https://{}.hexdocs.pm/{v}", package.replace('_', "-"))
    } else {
        format!("https://hexdocs.pm/{package}/{v}")
    }
}

/// The docs URL for `version` of `package`, or `None` when that release has no published
/// docs ("no docs for this version" in the UI; the package root may still have docs).
pub fn release_docs_url(package: &Package, version: &str) -> Option<String> {
    let r = package.releases.iter().find(|r| r.version == version)?;
    r.has_docs
        .then(|| hexdocs_url(&package.name, Some(version)))
}

/// What a docs anchor points at.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Anchor<'a> {
    /// The module page.
    Module,
    /// A function or macro: `#name/arity`.
    Function(&'a str, u32),
    /// A type: `#t:name/arity`.
    Type(&'a str, u32),
    /// A callback: `#c:name/arity`.
    Callback(&'a str, u32),
}

/// ExDoc's page for `module` (`Jason.Encoder`) under a version's docs root, with an
/// optional anchor.
pub fn module_docs_url(docs_root: &str, module: &str, anchor: Anchor<'_>) -> String {
    let root = docs_root.trim_end_matches('/');
    let module = module.strip_prefix("Elixir.").unwrap_or(module);
    let frag = match anchor {
        Anchor::Module => String::new(),
        Anchor::Function(n, a) => format!("#{}/{a}", frag_encode(n)),
        Anchor::Type(n, a) => format!("#t:{}/{a}", frag_encode(n)),
        Anchor::Callback(n, a) => format!("#c:{}/{a}", frag_encode(n)),
    };
    format!("{root}/{module}.html{frag}")
}

fn frag_encode(s: &str) -> String {
    let mut o = String::new();
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"_?!-.~".contains(&b) {
            o.push(b as char);
        } else {
            o.push_str(&format!("%{b:02X}"));
        }
    }
    o
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hexdocs_urls() {
        assert_eq!(
            hexdocs_url("jason", Some("1.4.5")),
            "https://jason.hexdocs.pm/1.4.5/"
        );
        assert_eq!(
            hexdocs_url("phoenix_live_view", Some("1.0.0")),
            "https://phoenix-live-view.hexdocs.pm/1.0.0/"
        );
        assert_eq!(hexdocs_url("plug", None), "https://plug.hexdocs.pm/");
        assert_eq!(
            hexdocs_url("search", Some("0.1.0")),
            "https://hexdocs.pm/search/0.1.0/"
        );
        assert_eq!(
            hexdocs_url("Foo", Some("0.1.0")),
            "https://hexdocs.pm/Foo/0.1.0/"
        );
        assert_eq!(
            module_docs_url(
                "https://jason.hexdocs.pm/1.4.5/",
                "Elixir.Jason",
                Anchor::Function("encode!", 2)
            ),
            "https://jason.hexdocs.pm/1.4.5/Jason.html#encode!/2"
        );
        assert_eq!(
            module_docs_url(
                "https://plug.hexdocs.pm/1.20.6",
                "Plug.Conn",
                Anchor::Type("t", 0)
            ),
            "https://plug.hexdocs.pm/1.20.6/Plug.Conn.html#t:t/0"
        );
    }
}
