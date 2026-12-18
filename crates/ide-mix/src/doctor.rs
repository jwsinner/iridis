//! Toolchain doctor findings as data (spec MX-02, §8.4, §9.2): each problem has a severity,
//! a one-sentence user-facing message, an optional suggested fix and a copyable diagnostic
//! text. The full report is [`crate::toolchain::Toolchain::diagnostic_text`].

use std::fmt;

use crate::decl::ToolName;
use crate::manager::Manager;

/// An executable of the toolchain.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ToolKind {
    /// `elixir`.
    Elixir,
    /// `mix`.
    Mix,
    /// `iex`.
    Iex,
    /// `erl`.
    Erl,
}

impl ToolKind {
    /// All four, in report order.
    pub const ALL: [ToolKind; 4] = [Self::Elixir, Self::Mix, Self::Iex, Self::Erl];

    /// Executable base name: `elixir`, `mix`, `iex`, `erl`.
    pub fn name(self) -> &'static str {
        match self {
            Self::Elixir => "elixir",
            Self::Mix => "mix",
            Self::Iex => "iex",
            Self::Erl => "erl",
        }
    }

    /// The declared tool that provides it.
    pub fn provider(self) -> ToolName {
        match self {
            Self::Erl => ToolName::Erlang,
            _ => ToolName::Elixir,
        }
    }
}

impl fmt::Display for ToolKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

/// How bad a problem is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Severity {
    /// Worth knowing; nothing is degraded.
    Info,
    /// Works, but possibly not as the user expects.
    Warning,
    /// The toolchain cannot be used as resolved (or only in fallback mode).
    Error,
}

impl fmt::Display for Severity {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Info => "info",
            Self::Warning => "warning",
            Self::Error => "error",
        })
    }
}

/// What kind of problem; stable for programmatic handling (UI icons, tests).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ProblemKind {
    /// The tool was not found by the configured method.
    NotFound(ToolKind),
    /// The tool was found but did not run or answered nonsense.
    Broken(ToolKind),
    /// The toolchain is outside the supported window (fallback mode).
    OutsideWindow,
    /// Elixir was compiled with a different OTP major than the one it runs on.
    OtpMismatch {
        /// OTP major Elixir was compiled with.
        compiled_with: u32,
        /// OTP major it runs on.
        running: u32,
    },
    /// `mix` or `iex` comes from a different installation than `elixir`.
    SplitInstall(ToolKind),
    /// Elixir ran on a different OTP installation than the resolved `erl`.
    RuntimeMismatch,
    /// A shim could not be resolved to the real binary.
    ShimUnresolved(ToolKind),
    /// The project declares versions but the version manager is not installed.
    ManagerMissing(Manager),
    /// Running the version manager failed.
    ManagerFailed(Manager),
    /// The version manager refused the project's configuration until the user trusts it in
    /// the manager itself (`mise trust`).
    ManagerUntrusted(Manager),
    /// A declared version is not installed.
    DeclaredNotInstalled(ToolName),
    /// The resolved version differs from the declared one.
    DeclaredMismatch(ToolName),
    /// A declaration file could not be parsed.
    DeclarationUnreadable,
    /// The GUI's `PATH` differs from the login shell's in a way that matters.
    PathDiffers,
    /// The toolchain was found through the login shell's `PATH` only.
    FoundViaLoginShell,
    /// The login shell could not be queried.
    LoginShellFailed,
    /// Untrusted project: versions come from files only and nothing was run.
    StaticOnly,
    /// Standard-library `JSON` is missing (Elixir < 1.18): the project probe cannot run.
    NoJson,
    /// Nothing else resolved to a usable toolchain, so one from the official installer's
    /// directory (`~/.elixir-install`) is used (ticket C-14, ADR 0385).
    UsingInstalled,
}

/// One doctor finding.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Problem {
    /// What kind.
    pub kind: ProblemKind,
    /// How bad.
    pub severity: Severity,
    /// One or two user-facing sentences.
    pub message: String,
    /// Suggested action, if there is one ("Run `mise install` in the project").
    pub fix: Option<String>,
    /// Copyable diagnostic text: paths, commands, raw tool output. May be empty.
    pub detail: String,
}

impl Problem {
    /// A problem without fix or detail.
    pub fn new(kind: ProblemKind, severity: Severity, message: impl Into<String>) -> Self {
        Self {
            kind,
            severity,
            message: message.into(),
            fix: None,
            detail: String::new(),
        }
    }

    /// With a suggested action.
    pub fn fix(mut self, fix: impl Into<String>) -> Self {
        self.fix = Some(fix.into());
        self
    }

    /// With copyable detail text.
    pub fn detail(mut self, detail: impl Into<String>) -> Self {
        self.detail = detail.into();
        self
    }

    /// The problem as copyable text: severity, message, fix and detail.
    pub fn diagnostic(&self) -> String {
        let mut s = format!("[{}] {}", self.severity, self.message);
        if let Some(f) = &self.fix {
            s.push_str("\n  fix: ");
            s.push_str(f);
        }
        for line in self.detail.lines() {
            s.push_str("\n  | ");
            s.push_str(line);
        }
        s
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn diagnostic_text() {
        let p = Problem::new(
            ProblemKind::NotFound(ToolKind::Elixir),
            Severity::Error,
            "Elixir was not found.",
        )
        .fix("Install Elixir.")
        .detail("PATH=/usr/bin\nsearched: /usr/bin");
        assert_eq!(
            p.diagnostic(),
            "[error] Elixir was not found.\n  fix: Install Elixir.\n  | PATH=/usr/bin\n  | searched: /usr/bin"
        );
        assert!(Severity::Error > Severity::Warning);
        assert_eq!(ToolKind::Erl.provider(), ToolName::Erlang);
    }
}
