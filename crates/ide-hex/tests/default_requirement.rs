//! C-11 acceptance: "default requirement verified against the hex.pm configuration snippet
//! for ≥ 1.0 and 0.x packages" (W12 step 5). The snippet hex.pm returns as
//! `configs["mix.exs"]` for a release must equal the tuple the planner would insert for
//! that release with the default requirement.
//!
//! Recorded responses (`tests/data/hex`, captured from hex.pm on 2026-12-18) run always;
//! `live_snippets_match` re-checks against hex.pm itself (`cargo test -p ide-hex --test
//! default_requirement -- --ignored`).

use std::path::Path;

use ide_hex::api::{Cache, HexClient, RecordedTransport, Release, UreqTransport};
use ide_hex::planner::{AddRequest, TupleStyle, dep_tuple};
use ide_hex::{Version, default_requirement};

fn recorded() -> HexClient {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data/hex");
    HexClient::with(
        Box::new(RecordedTransport::from_dir(&dir).unwrap()),
        Cache::new(None),
    )
}

/// The tuple Iridis proposes for `release` of `package`.
fn proposed(package: &str, release: &Release) -> String {
    let v = Version::parse(&release.version).unwrap();
    let mut r = AddRequest::new(package, default_requirement(&v));
    r.app = release.meta.app.clone().filter(|a| a != package);
    dep_tuple(&r, TupleStyle::default())
}

fn check(client: &HexClient, package: &str) -> (String, String) {
    let pkg = client.package(package).unwrap().value;
    let stable = pkg.latest_stable_version.clone().expect("a stable release");
    let rel = client.release(package, &stable).unwrap().value;
    let ours = proposed(package, &rel);
    let theirs = rel
        .configs
        .mix
        .clone()
        .expect("hex.pm sends a mix.exs snippet");
    assert_eq!(ours, theirs, "{package} {stable}");
    // The package-level snippet is for the same release.
    assert_eq!(
        pkg.configs.mix.as_deref(),
        Some(theirs.as_str()),
        "{package}"
    );
    (stable, ours)
}

#[test]
fn recorded_snippets_match() {
    let c = recorded();
    let cases = [
        // ≥ 1.0: `~> MAJOR.MINOR`
        ("jason", "1.4.5", r#"{:jason, "~> 1.4"}"#),
        ("plug", "1.20.6", r#"{:plug, "~> 1.20"}"#),
        ("phoenix", "1.8.19", r#"{:phoenix, "~> 1.8"}"#),
        ("mint", "1.12.1", r#"{:mint, "~> 1.12"}"#),
        ("telemetry", "1.4.3", r#"{:telemetry, "~> 1.4"}"#),
        // 0.x: `~> 0.MINOR.PATCH`
        ("ex_doc", "0.40.5", r#"{:ex_doc, "~> 0.40.5"}"#),
        ("req", "0.7.5", r#"{:req, "~> 0.7.5"}"#),
        // OTP app differs from the package: `hex:` option.
        (
            "eini_beam",
            "2.2.5",
            r#"{:eini, "~> 2.2", hex: :eini_beam}"#,
        ),
    ];
    for (pkg, version, tuple) in cases {
        let (v, ours) = check(&c, pkg);
        assert_eq!((v.as_str(), ours.as_str()), (version, tuple));
    }
}

#[test]
fn default_release_skips_prereleases_and_retired() {
    let c = recorded();
    // jason's newest version is a pre-release; the default is the newest stable.
    let jason = c.package("jason").unwrap().value;
    assert_eq!(jason.latest_version.as_deref(), Some("1.5.0-alpha.2"));
    assert_eq!(jason.default_release(false).unwrap().version, "1.4.5");
    assert_eq!(
        jason.default_release(true).unwrap().version,
        "1.5.0-alpha.2"
    );
    let pre = Version::parse("1.5.0-alpha.2").unwrap();
    assert_eq!(default_requirement(&pre), "~> 1.5.0-alpha.2");
    // plug has retired releases; none of them is ever proposed.
    let plug = c.package("plug").unwrap().value;
    assert!(!plug.retirements.is_empty());
    let d = plug.default_release(false).unwrap();
    assert!(plug.retirement(&d.version).is_none());
    assert!(plug.retirement("1.13.0").is_some());
}

#[test]
#[ignore = "network: compares against hex.pm live"]
fn live_snippets_match() {
    let c = HexClient::with(Box::new(UreqTransport::new()), Cache::new(None));
    for pkg in [
        "jason",
        "plug",
        "phoenix",
        "ecto",
        "ex_doc",
        "req",
        "nimble_options",
        "telemetry",
        "eini_beam",
        "credo",
    ] {
        let (v, ours) = check(&c, pkg);
        eprintln!("{pkg} {v}: {ours}");
    }
}
