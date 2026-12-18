//! The installer's toolchains as the last layer of toolchain resolution (ADR 0385).
//!
//! [`resolve`] wraps [`ide_mix::resolve`] (ADR 0051) unchanged: explicit paths, version
//! managers, the inherited `PATH` (plus the GUI-launch fix-ups of `ide_mix::launch_env`,
//! ADR 0370) and the login shell come first, so an existing asdf, mise, Homebrew or distro
//! install is found and used as is. Only when that gives no usable toolchain, and the method
//! is `auto` or `inherited`, does it look in the official installer's directory
//! (`~/.elixir-install`, where Iridis installs too), pick the best pair there for what the
//! project asks, and resolve again with those executables. The result's tools say
//! `Method::Installed`, and a `UsingInstalled` problem explains the substitution, so it is
//! never silent.
//!
//! Every process the IDE starts from the result (Mix, IEx, tests, runs, Expert) gets
//! `Toolchain::env`, whose `PATH` starts with the chosen bin directories: that is the
//! "PATH work" for the IDE's own processes; nothing is written to the user's shell files.
//!
//! Cost when the first resolution is usable: nothing. Otherwise: two `read_dir`s and a `stat`
//! per install, plus a second resolution (files only when untrusted; one `elixir` probe when
//! trusted).

use std::path::Path;

use ide_mix::ElixirVersion;
use ide_mix::doctor::{Problem, ProblemKind, Severity};
use ide_mix::toolchain::{ExplicitPaths, LoginShell, Method, MethodConfig, Request, Toolchain};
use ide_mix::window::{self, WindowStatus};
use ide_proc::Supervisor;

use crate::catalog::Tool;
use crate::compat;
use crate::layout::{self, Installed, Installs, Layout};
use crate::request::{Requested, VersionReq};
use crate::select::{cmp_otp, otp_major};

/// Resolves like [`ide_mix::resolve`], falling back to installs under `layout` (see the
/// module docs). Blocking; run it off the UI thread.
pub fn resolve(sup: &Supervisor, req: &Request, layout: Option<&Layout>) -> Toolchain {
    let first = ide_mix::resolve(sup, req);
    if first.is_usable() || !matches!(req.method, MethodConfig::Auto | MethodConfig::Inherited) {
        return first;
    }
    let Some(layout) = layout else {
        return first;
    };
    let installs = layout.discover();
    let requested = Requested::from_declarations(&first.declarations, req.project.as_deref());
    let Some((ex, otp)) = best_pair(&installs, &requested) else {
        return first;
    };
    let mut second_req = req.clone();
    second_req.method = MethodConfig::Explicit(ExplicitPaths {
        elixir: Some(layout::executable(&ex.dir, Tool::Elixir)),
        erl: Some(layout::executable(&otp.dir, Tool::Otp)),
        mix: None,
    });
    second_req.login_shell = LoginShell::Never;
    let mut tc = ide_mix::resolve(sup, &second_req);
    if !tc.is_usable() {
        return first;
    }
    for t in [&mut tc.elixir, &mut tc.mix, &mut tc.iex, &mut tc.erl]
        .into_iter()
        .flatten()
    {
        t.method = Method::Installed;
    }
    let why = first
        .problems
        .iter()
        .filter(|p| p.severity == Severity::Error)
        .map(|p| p.message.clone())
        .collect::<Vec<_>>()
        .join(" ");
    let declared = !requested.is_empty();
    let mut p = Problem::new(
        ProblemKind::UsingInstalled,
        if declared {
            Severity::Warning
        } else {
            Severity::Info
        },
        format!(
            "Using Elixir {} on Erlang/OTP {} from {} because no other usable toolchain was \
             found.",
            ex.version,
            otp.version,
            layout.root.display()
        ),
    )
    .detail(format!(
        "elixir: {}\nerl: {}\nfirst resolution: {why}",
        ex.dir.display(),
        otp.dir.display()
    ));
    if declared {
        p = p.fix(
            "Install the declared versions with your version manager, or open the toolchain \
             doctor to install them.",
        );
    }
    tc.problems.push(p);
    tc.problems.sort_by_key(|p| std::cmp::Reverse(p.severity));
    tc.spawned += first.spawned;
    tc.elapsed += first.elapsed;
    tc
}

/// `(matches the Elixir request, matches the OTP request, in the window, exact build)`.
type Score = (u8, u8, u8, u8);

/// The best usable `(elixir, otp)` pair in `installs` for `req`: compatible (Elixir's table,
/// zip built for an OTP no newer than the runtime), then matching the request, then inside
/// the supported window, then newest.
pub fn best_pair<'a>(
    installs: &'a Installs,
    req: &Requested,
) -> Option<(&'a Installed, &'a Installed)> {
    let mut best: Option<(Score, &Installed, &Installed)> = None;
    for ex in &installs.elixir {
        let Some(ev) = ElixirVersion::parse(&ex.version) else {
            continue;
        };
        for otp in &installs.otp {
            let Some(major) = otp_major(&otp.version) else {
                continue;
            };
            if !compat::supports(&ev, major) || ex.elixir_otp.is_some_and(|b| b > major) {
                continue;
            }
            let ex_match = req.elixir.as_ref().is_none_or(|r| {
                r.version.matches(&ex.version) && r.otp.is_none_or(|o| ex.elixir_otp == Some(o))
            });
            let otp_match = req.otp.as_ref().is_none_or(|r| r.matches(&otp.version));
            let in_window = matches!(
                window::classify(Some(&ev), Some(major)),
                WindowStatus::Inside(_)
            );
            let exact_build = ex.elixir_otp == Some(major);
            let score = (
                u8::from(ex_match),
                u8::from(otp_match),
                u8::from(in_window),
                u8::from(exact_build),
            );
            let better = match &best {
                None => true,
                Some((s, bex, botp)) => {
                    score > *s
                        || (score == *s
                            && (ElixirVersion::parse(&bex.version).is_none_or(|b| ev > b)
                                || (ex.version == bex.version
                                    && cmp_otp(&otp.version, &botp.version).is_gt())))
                }
            };
            if better {
                best = Some((score, ex, otp));
            }
        }
    }
    best.map(|(_, e, o)| (e, o))
}

/// True if `version` satisfies an optional request (doctor helper).
pub fn satisfies(req: Option<&VersionReq>, version: &str) -> bool {
    req.is_none_or(|r| r.matches(version))
}

/// Where the toolchain's executables live, for messages: the Elixir root.
pub fn elixir_root(tc: &Toolchain) -> Option<&Path> {
    tc.elixir.as_ref()?.path.parent()?.parent()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::request::ElixirReq;
    use std::path::PathBuf;

    fn inst(tool: Tool, v: &str, otp: Option<u32>) -> Installed {
        Installed {
            tool,
            version: v.into(),
            elixir_otp: otp,
            dir: PathBuf::from(format!("/r/{v}-{otp:?}")),
            by_iridis: true,
        }
    }

    fn installs() -> Installs {
        Installs {
            otp: vec![
                inst(Tool::Otp, "29.2", None),
                inst(Tool::Otp, "28.5.0.10", None),
                inst(Tool::Otp, "26.2.5.9", None),
            ],
            elixir: vec![
                inst(Tool::Elixir, "1.20.5", Some(29)),
                inst(Tool::Elixir, "1.19.7", Some(28)),
                inst(Tool::Elixir, "1.18.4", Some(26)),
            ],
            incomplete: vec![],
        }
    }

    fn pick(req: Requested) -> (String, String) {
        let i = installs();
        let (e, o) = best_pair(&i, &req).unwrap();
        (e.version.clone(), o.version.clone())
    }

    #[test]
    fn picks_newest_in_window_by_default() {
        assert_eq!(pick(Requested::default()), ("1.20.5".into(), "29.2".into()));
    }

    #[test]
    fn honours_requests() {
        let r = Requested {
            elixir: Some(ElixirReq::parse("1.19")),
            ..Requested::default()
        };
        assert_eq!(pick(r), ("1.19.7".into(), "28.5.0.10".into()));
        let r = Requested {
            otp: Some(VersionReq::parse("26")),
            ..Requested::default()
        };
        assert_eq!(pick(r), ("1.18.4".into(), "26.2.5.9".into()));
        // Nothing matches 1.17: still the best usable pair (resolution reports the mismatch).
        let r = Requested {
            elixir: Some(ElixirReq::parse("1.17.3")),
            ..Requested::default()
        };
        assert_eq!(pick(r), ("1.20.5".into(), "29.2".into()));
    }

    #[test]
    fn never_pairs_incompatible() {
        let i = Installs {
            otp: vec![inst(Tool::Otp, "29.2", None)],
            elixir: vec![inst(Tool::Elixir, "1.19.7", Some(28))],
            incomplete: vec![],
        };
        assert!(best_pair(&i, &Requested::default()).is_none());
        // A zip built for a newer OTP than the runtime is never used.
        let i = Installs {
            otp: vec![inst(Tool::Otp, "28.5.0.10", None)],
            elixir: vec![inst(Tool::Elixir, "1.20.5", Some(29))],
            incomplete: vec![],
        };
        assert!(best_pair(&i, &Requested::default()).is_none());
    }
}
