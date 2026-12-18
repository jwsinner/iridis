//! The toolchain doctor's model (ADR 0384): what was found, where it came from, what the
//! project asks for, whether Expert supports it, and what the user can do, as plain data.
//!
//! Built from a resolved [`Toolchain`] (ADR 0051, through [`crate::resolve`]), the installs
//! under the [`Layout`] and the project's request; no process is run and nothing is
//! downloaded. For an untrusted project the request only *suggests* an install: the action
//! is the same button, and the click is the user's own decision (G9).

use std::path::PathBuf;

use ide_mix::doctor::{ProblemKind, Severity, ToolKind};
use ide_mix::toolchain::{Method, Toolchain, Trust};
use ide_mix::window::WindowStatus;

use crate::catalog::Catalog;
use crate::compat::{self, ExpertSupport};
use crate::layout::{Installs, Layout};
use crate::platform::{Platform, PlatformError};
use crate::request::Requested;
use crate::select::{self, SelectError, Selection};

/// Overall state, for the headline and the status-bar dot.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Health {
    /// Usable, inside the window, matching the request.
    Ready,
    /// Usable but with warnings (mismatch with the request, fallback install, caveats).
    Attention,
    /// Not usable: missing, broken or outside the window.
    Missing,
}

/// One row of the "found" table.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ToolRow {
    /// `Elixir`, `Erlang/OTP`, `Mix`.
    pub label: &'static str,
    /// Version, if known.
    pub version: Option<String>,
    /// Executable, if found.
    pub path: Option<PathBuf>,
    /// Where it came from: `mise`, `inherited PATH`, `~/.elixir-install`, plus shim and
    /// declaration notes.
    pub source: String,
}

/// Something the user can do.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Action {
    /// Install this pair (one click; shows the plan first).
    Install {
        /// The pair.
        selection: Selection,
        /// The file that asked for it, if any (for "suggested by .tool-versions").
        suggested_by: Option<PathBuf>,
        /// True if every archive is pinned (no network lookup before downloading).
        pinned: bool,
    },
    /// The request is not in the offline catalog: look it up online first, then install.
    LookUpAndInstall {
        /// What is asked for, as written.
        requested: String,
        /// The file that asked for it.
        suggested_by: Option<PathBuf>,
    },
    /// The version manager in use can install the declared versions itself.
    RunManager {
        /// The command, to copy.
        command: String,
    },
    /// Put the chosen toolchain on the user's shell `PATH` too (opt-in; shows the lines).
    AddToShellProfile,
}

/// The doctor's model.
#[derive(Clone, Debug)]
pub struct Report {
    /// Overall state.
    pub health: Health,
    /// One sentence.
    pub headline: String,
    /// Elixir, Erlang/OTP and Mix.
    pub tools: Vec<ToolRow>,
    /// What the project asks for, one line per tool, with the file.
    pub requested: Vec<String>,
    /// Differences between what is asked for and what was found.
    pub mismatches: Vec<String>,
    /// The pinned Expert's support for the found toolchain.
    pub expert: ExpertSupport,
    /// The supported-window line.
    pub window: String,
    /// Problems from resolution, most severe first: `(severity, message, fix)`.
    pub problems: Vec<(Severity, String, Option<String>)>,
    /// Installs under the installer's directory, one line each.
    pub installs: Vec<String>,
    /// The installer's directory.
    pub install_root: Option<PathBuf>,
    /// Actions, most useful first.
    pub actions: Vec<Action>,
    /// No prebuilt toolchain fits this machine (the install action is then absent).
    pub platform_error: Option<String>,
    /// The project is untrusted: versions were read from files and nothing was run.
    pub untrusted: bool,
}

/// Inputs to [`report`].
pub struct Input<'a> {
    /// The resolved toolchain.
    pub toolchain: &'a Toolchain,
    /// What is installed under the installer's directory.
    pub installs: &'a Installs,
    /// That directory.
    pub layout: Option<&'a Layout>,
    /// What the project asks for.
    pub requested: &'a Requested,
    /// The machine.
    pub platform: &'a Result<Platform, PlatformError>,
}

fn source_of(t: &ide_mix::Tool) -> String {
    let mut s = t.method.to_string();
    if let Some(sh) = &t.shim {
        s.push_str(match sh {
            ide_mix::manager::Shim::Manager(_) => " (via shim)",
            ide_mix::manager::Shim::Scoop(_) => " (via Scoop shim)",
        });
    }
    if let Some(d) = &t.declared_by
        && let Some(n) = d.file_name()
    {
        s.push_str(&format!(", declared in {}", n.to_string_lossy()));
    }
    s
}

/// Builds the doctor's model (pure).
pub fn report(input: &Input<'_>) -> Report {
    let tc = input.toolchain;
    let v = &tc.versions;
    let mut tools = vec![
        ToolRow {
            label: "Elixir",
            version: v.elixir.as_ref().map(ToString::to_string),
            path: tc.elixir.as_ref().map(|t| t.path.clone()),
            source: tc.elixir.as_ref().map_or("not found".to_owned(), source_of),
        },
        ToolRow {
            label: "Erlang/OTP",
            version: v.otp.as_ref().map(ToString::to_string),
            path: tc.erl.as_ref().map(|t| t.path.clone()),
            source: tc.erl.as_ref().map_or("not found".to_owned(), source_of),
        },
    ];
    tools.push(ToolRow {
        label: "Mix",
        version: tc
            .mix
            .as_ref()
            .and(v.elixir.as_ref())
            .map(ToString::to_string),
        path: tc.mix.as_ref().map(|t| t.path.clone()),
        source: tc.mix.as_ref().map_or("not found".to_owned(), source_of),
    });

    // Request and mismatches.
    let req = input.requested;
    let mut requested = Vec::new();
    let mut mismatches = Vec::new();
    let file = |p: &Option<PathBuf>| {
        p.as_ref()
            .and_then(|p| p.file_name())
            .map_or(String::new(), |n| format!(" by {}", n.to_string_lossy()))
    };
    if let Some(e) = &req.elixir {
        requested.push(format!("Elixir {e} requested{}", file(&req.elixir_source)));
        if let Some(found) = &v.elixir
            && !e.version.matches(&found.to_string())
        {
            mismatches.push(format!("Elixir {e} is requested; {found} was found."));
        }
    }
    if let Some(o) = &req.otp {
        requested.push(format!("Erlang/OTP {o} requested{}", file(&req.otp_source)));
        if let Some(found) = &v.otp
            && !o.matches(&found.full)
        {
            mismatches.push(format!("Erlang/OTP {o} is requested; {found} was found."));
        }
    }

    let expert = compat::expert_support(v.elixir.as_ref(), v.otp.as_ref().map(|o| o.major));
    let window = match &tc.window {
        WindowStatus::Inside(c) => format!("Supported ({c})."),
        WindowStatus::Outside { reason } => reason.clone(),
        WindowStatus::Unknown => "Unknown until Elixir and Erlang/OTP are found.".to_owned(),
    };
    let problems = tc
        .problems
        .iter()
        .filter(|p| p.kind != ProblemKind::StaticOnly)
        .map(|p| (p.severity, p.message.clone(), p.fix.clone()))
        .collect();
    let installs = install_lines(input.installs);

    let usable = tc.is_usable();
    let fallback = tc
        .elixir
        .as_ref()
        .is_some_and(|t| t.method == Method::Installed);
    let health = if !usable {
        Health::Missing
    } else if !mismatches.is_empty()
        || fallback
        || tc.worst() == Some(Severity::Warning)
        || matches!(expert, ExpertSupport::No(_))
    {
        Health::Attention
    } else {
        Health::Ready
    };
    let headline = match health {
        Health::Ready => format!("Ready: {}.", tc.summary()),
        Health::Attention if fallback => format!(
            "Working: {}, from the Iridis install directory.",
            tc.summary()
        ),
        Health::Attention => format!("Working, with warnings: {}.", tc.summary()),
        Health::Missing if tc.elixir.is_none() || tc.erl.is_none() => {
            "Elixir and Erlang/OTP are needed to build, test and run this project.".to_owned()
        }
        Health::Missing => format!("Not usable: {}.", tc.summary()),
    };

    // Actions.
    let mut actions = Vec::new();
    let platform_error = input.platform.as_ref().err().map(ToString::to_string);
    let wants_install = !usable || !mismatches.is_empty();
    if wants_install {
        if let Some(cmd) = manager_command(tc) {
            actions.push(Action::RunManager { command: cmd });
        }
        if input.platform.is_ok() {
            let suggested_by = req.elixir_source.clone().or(req.otp_source.clone());
            match select::select(req, &Catalog::pinned()) {
                Ok(selection) => {
                    let already = input.installs.otp(&selection.otp).is_some()
                        && input
                            .installs
                            .elixir(&selection.elixir, selection.elixir_otp)
                            .is_some();
                    if !already {
                        actions.push(Action::Install {
                            selection,
                            suggested_by,
                            pinned: true,
                        });
                    }
                }
                Err(SelectError::NoMatch { online: false, .. }) => {
                    let mut what = Vec::new();
                    if let Some(e) = &req.elixir {
                        what.push(format!("Elixir {e}"));
                    }
                    if let Some(o) = &req.otp {
                        what.push(format!("Erlang/OTP {o}"));
                    }
                    actions.push(Action::LookUpAndInstall {
                        requested: what.join(" and "),
                        suggested_by,
                    });
                }
                Err(_) => {
                    // Not installable as requested; offer the recommended pair instead.
                    if let Ok(selection) = select::select(&Requested::default(), &Catalog::pinned())
                    {
                        actions.push(Action::Install {
                            selection,
                            suggested_by: None,
                            pinned: true,
                        });
                    }
                }
            }
        }
    }
    if usable && fallback {
        actions.push(Action::AddToShellProfile);
    }

    Report {
        health,
        headline,
        tools,
        requested,
        mismatches,
        expert,
        window,
        problems,
        installs,
        install_root: input.layout.map(|l| l.root.clone()),
        actions,
        platform_error,
        untrusted: matches!(tc.trust, Trust::Untrusted),
    }
}

/// `mise install` / `asdf install` when that manager is in use and a declared version is
/// missing.
fn manager_command(tc: &Toolchain) -> Option<String> {
    let m = tc.manager.as_ref()?;
    m.executable.as_ref()?;
    tc.problems
        .iter()
        .any(|p| matches!(p.kind, ProblemKind::DeclaredNotInstalled(_)))
        .then(|| format!("{} install", m.manager))
}

fn install_lines(i: &Installs) -> Vec<String> {
    let mut out = Vec::new();
    for x in &i.elixir {
        out.push(format!(
            "Elixir {} (OTP {} build) in {}{}",
            x.version,
            x.elixir_otp.unwrap_or(0),
            x.dir.display(),
            if x.by_iridis {
                ", installed by Iridis"
            } else {
                ""
            }
        ));
    }
    for x in &i.otp {
        out.push(format!(
            "Erlang/OTP {} in {}{}",
            x.version,
            x.dir.display(),
            if x.by_iridis {
                ", installed by Iridis"
            } else {
                ""
            }
        ));
    }
    out
}

/// The doctor as copyable text: the resolution report plus the installer's view.
pub fn text(r: &Report, tc: &Toolchain) -> String {
    let mut s = tc.diagnostic_text();
    s.push_str(&format!("doctor: {}\n", r.headline));
    for l in &r.requested {
        s.push_str(&format!("requested: {l}\n"));
    }
    for l in &r.mismatches {
        s.push_str(&format!("mismatch: {l}\n"));
    }
    s.push_str(&format!(
        "expert {}: {}\n",
        ide_mix::EXPERT.version,
        match &r.expert {
            ExpertSupport::Yes => "supported".to_owned(),
            ExpertSupport::Caveat(c) => format!("supported; {c}"),
            ExpertSupport::No(why) => why.clone(),
            ExpertSupport::Unknown => "unknown".to_owned(),
        }
    ));
    if let Some(root) = &r.install_root {
        s.push_str(&format!("install directory: {}\n", root.display()));
    }
    for l in &r.installs {
        s.push_str(&format!("installed: {l}\n"));
    }
    if let Some(e) = &r.platform_error {
        s.push_str(&format!("installer: {e}\n"));
    }
    for a in &r.actions {
        s.push_str(&format!(
            "action: {}\n",
            match a {
                Action::Install { selection, .. } => format!("install {}", selection.label()),
                Action::LookUpAndInstall { requested, .. } => {
                    format!("look up {requested} online and install")
                }
                Action::RunManager { command } => format!("run `{command}`"),
                Action::AddToShellProfile => "add to shell profile".to_owned(),
            }
        ));
    }
    s
}

/// Version of `kind` in `tc`, for small labels.
pub fn version_of(tc: &Toolchain, kind: ToolKind) -> Option<String> {
    match kind {
        ToolKind::Erl => tc.versions.otp.as_ref().map(ToString::to_string),
        _ => tc.versions.elixir.as_ref().map(ToString::to_string),
    }
}

#[cfg(test)]
mod tests;
