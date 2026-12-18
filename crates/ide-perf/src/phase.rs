//! The phases the IDE marks (tickets.md §3.2).
//!
//! Each phase has a stable dotted name used in trace files and in `perf/e2e.toml`. Names are
//! part of the trace format: renaming one is a format change (bump
//! [`crate::trace::FORMAT_VERSION`]). New phases are appended; discriminants never change.

/// A point in the IDE's life that end-to-end measurements are taken against.
///
/// `ttw.*` metrics run from the user's intent (the launch, recorded by the harness) to a
/// phase; `s2f.*` metrics run from [`Phase::SaveIssued`] to a phase. [`Phase::metric`] names
/// the metric a phase ends.
#[repr(u16)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[non_exhaustive]
pub enum Phase {
    /// `main` started (recorded by [`crate::init`]).
    ProcessStart = 0,
    /// The first frame was presented. Ends `launch.cold`.
    FirstFrame = 1,
    /// The previous session's workspace state (tree, tabs, layout) is restored.
    WorkspaceRestored = 2,
    /// The last file is visible and editable. Ends `ttw.s1`.
    FileVisible = 3,
    /// Syntactic navigation is ready across workspace and deps. Ends `ttw.s2`.
    SyntacticIndexReady = 4,
    /// Expert answers go-to-definition. Ends `ttw.s3`.
    ExpertReady = 5,
    /// The first test or app run is possible. Ends `ttw.s4`.
    FirstRunnable = 6,
    /// The user saved a file. Starts every `s2f.*` metric.
    SaveIssued = 7,
    /// Diagnostics for the saved change are shown. Ends `s2f.diag`.
    DiagnosticsShown = 8,
    /// The selected (or stale) tests' result is shown. Ends `s2f.test`.
    TestResultShown = 9,
    /// The running app or IEx session reflects the change. Ends `s2f.app`.
    AppReflected = 10,
}

impl Phase {
    /// Every phase, in discriminant order.
    pub const ALL: [Phase; 11] = [
        Phase::ProcessStart,
        Phase::FirstFrame,
        Phase::WorkspaceRestored,
        Phase::FileVisible,
        Phase::SyntacticIndexReady,
        Phase::ExpertReady,
        Phase::FirstRunnable,
        Phase::SaveIssued,
        Phase::DiagnosticsShown,
        Phase::TestResultShown,
        Phase::AppReflected,
    ];

    /// The stable name written to trace files.
    pub const fn name(self) -> &'static str {
        match self {
            Phase::ProcessStart => "process.start",
            Phase::FirstFrame => "ui.first_frame",
            Phase::WorkspaceRestored => "workspace.restored",
            Phase::FileVisible => "editor.file_visible",
            Phase::SyntacticIndexReady => "index.syntactic_ready",
            Phase::ExpertReady => "lsp.expert_ready",
            Phase::FirstRunnable => "run.first_runnable",
            Phase::SaveIssued => "save.issued",
            Phase::DiagnosticsShown => "save.diagnostics_shown",
            Phase::TestResultShown => "save.test_result_shown",
            Phase::AppReflected => "save.app_reflected",
        }
    }

    /// The budget metric (tickets.md §3.2) this phase ends, if any.
    pub const fn metric(self) -> Option<&'static str> {
        match self {
            Phase::FirstFrame => Some("launch.cold"),
            Phase::FileVisible => Some("ttw.s1"),
            Phase::SyntacticIndexReady => Some("ttw.s2"),
            Phase::ExpertReady => Some("ttw.s3"),
            Phase::FirstRunnable => Some("ttw.s4"),
            Phase::DiagnosticsShown => Some("s2f.diag"),
            Phase::TestResultShown => Some("s2f.test"),
            Phase::AppReflected => Some("s2f.app"),
            Phase::ProcessStart | Phase::WorkspaceRestored | Phase::SaveIssued => None,
        }
    }

    /// Looks a phase up by its [`name`](Phase::name).
    pub fn from_name(name: &str) -> Option<Phase> {
        Phase::ALL.into_iter().find(|p| p.name() == name)
    }

    /// The phase with discriminant `id`, if any.
    pub const fn from_id(id: u16) -> Option<Phase> {
        if (id as usize) < Phase::ALL.len() {
            Some(Phase::ALL[id as usize])
        } else {
            None
        }
    }

    /// The discriminant, as stored in the ring buffer.
    pub const fn id(self) -> u16 {
        self as u16
    }
}

#[cfg(test)]
mod tests {
    use super::Phase;

    #[test]
    fn ids_and_names_round_trip() {
        for (i, p) in Phase::ALL.into_iter().enumerate() {
            assert_eq!(p.id() as usize, i);
            assert_eq!(Phase::from_id(p.id()), Some(p));
            assert_eq!(Phase::from_name(p.name()), Some(p));
        }
        assert_eq!(Phase::from_id(Phase::ALL.len() as u16), None);
        assert_eq!(Phase::from_name("nope"), None);
    }

    #[test]
    fn ttw_and_s2f_metrics_are_covered() {
        let metrics: Vec<_> = Phase::ALL.into_iter().filter_map(Phase::metric).collect();
        for m in [
            "ttw.s1",
            "ttw.s2",
            "ttw.s3",
            "ttw.s4",
            "s2f.diag",
            "s2f.test",
            "s2f.app",
            "launch.cold",
        ] {
            assert!(metrics.contains(&m), "{m} has no phase");
        }
    }
}
