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
    /// Toolchain resolution for the project started (toolchain span; ADR 0111).
    ToolchainResolveStart = 11,
    /// Toolchain resolution finished.
    ToolchainResolveEnd = 12,
    /// The Expert process was spawned (marked by `ide-lsp`). Starts the Expert toolchain span,
    /// which [`Phase::ExpertReady`] ends.
    ExpertSpawned = 13,
    /// Expert answered `initialize` (marked by `ide-lsp`; informational).
    ExpertInitialized = 14,
    /// Preparing the ExUnit formatter for the toolchain started (cache check or compile).
    FormatterPrepareStart = 15,
    /// The ExUnit formatter is ready (or failed).
    FormatterPrepareEnd = 16,
    /// The UI framework is initialised and the app's startup callback runs.
    AppInit = 17,
    /// The platform window exists and its root view is being built.
    WindowOpened = 18,
    /// The previous session's state was read from disk (or found absent).
    SessionRead = 19,
    /// The project's first tree is ready, not yet drawn: the walk, or since P-06 the
    /// saved tree once re-stat validated it (ADR 0350).
    ProjectWalked = 20,
    /// Floor runs only (`iridis --perf-floor`): one screen of the file read and highlighted.
    FloorHighlighted = 21,
    /// A Mix job's process was spawned (marked by `ide-mix`'s job queue; one per job).
    JobSpawned = 22,
    /// A Mix job's process tree ended (marked by `ide-mix`'s job queue; one per job).
    JobExited = 23,
    /// The IDE started a compile the user did not request (T5 violation; one per compile).
    /// `cargo xtask perf-e2e` counts these across the whole suite as `compile.redundant`,
    /// whose budget is 0 (ADR 0172).
    CompileRedundant = 24,
    /// The runtime helper attached to a run of the user's app (E-01; informational).
    RuntimeAttached = 25,
    /// The first measured runtime-workspace refresh started (perf-e2e driver; ADR 0346):
    /// a new tree with every supervisor expanded and a new 2,000-row process table.
    RuntimeRefreshFullStart = 26,
    /// That refresh's tree and table are applied on the UI thread (the budget's "request to
    /// applied model"). Ends `runtime.refresh.full`.
    RuntimeRefreshFullEnd = 27,
    /// The second measured refresh started (incremental: stamps and deltas, ADR 0292).
    RuntimeRefreshIncrementalStart = 28,
    /// Its models are applied. Ends `runtime.refresh.incremental`.
    RuntimeRefreshIncrementalEnd = 29,
    /// The frame showing the full refresh's models was drawn (informational).
    RuntimeRefreshFullDrawn = 30,
    /// The frame showing the incremental refresh's models was drawn (informational).
    RuntimeRefreshIncrementalDrawn = 31,
    /// The workspace index (project and `deps/`, built from the dependency and project
    /// caches on a worker after `ttw.s1`; P-06, ADR 0351) is published to the UI: syntactic
    /// workspace symbol search and go-to-module answer from it.
    WorkspaceIndexReady = 32,
    /// The perf driver for warm-on-open (`IRIDIS_PERF_WARM`, ADR 0403) asked for the first
    /// user run (`mix run`) after the warm-up: the "click". Starts `warm.first_run`.
    RunFirstRunStart = 33,
    /// That run's job finished and the UI thread has its record. Ends `warm.first_run`.
    RunFirstRunDone = 34,
    /// The last worker of the full measured refresh finished (request, decode, model update),
    /// stamped with that worker's time and marked on the UI thread when the models are
    /// applied. `.workers` → `.end` is the hand-off: the wait for the UI thread plus the
    /// apply (P-07, ADR 0391; informational).
    RuntimeRefreshFullWorkers = 35,
    /// The same for the incremental measured refresh.
    RuntimeRefreshIncrementalWorkers = 36,
    /// The Application view (C-03, ADR 0420) shows the folder's apps, modules and
    /// functions from the workspace index for the first time.
    AppBrowserReady = 37,
    /// The IDE asked a running app to load a saved change (C-10, ADR 0472): the Recompile
    /// action typed `recompile` into IEx, or the perf driver sent the request that stands in
    /// for the user's browser reload (a Phoenix code reloader recompiles on requests).
    /// Starts the app's part of `s2f.app` (toolchain time: the VM compiles).
    AppReloadRequested = 38,
    /// Mix's compile notification from the running app's own VM reached the IDE (C-10, ADR
    /// 0470; marked on the listener thread): the VM has loaded the change.
    AppCompiled = 39,
    /// perf driver only (`IRIDIS_PERF_APP`): the app's HTTP response shows the change.
    AppResponseOk = 40,
    /// A VM of the user's app started (a Run, Run in IEx, or a run configuration of IEx,
    /// `phx.server` or a long-running Mix task). `cargo xtask perf-e2e` counts starts beyond
    /// the first of each run across the suite as `vm.restart` (C-10, ADR 0473; budget 0).
    RunVmStarted = 41,
    /// A process hit a breakpoint, at the VM's own hit time (the engine's `t_hit`, mapped
    /// to the IDE's clock; DBG-10, ADR 0557). Starts `debug.break`.
    DebugHit = 42,
    /// The frame that shows that stop (the Debug panel, the execution line) was drawn and
    /// presented. Ends `debug.break`.
    DebugBreakShown = 43,
    /// A step was asked for (DBG-04's engine; the driver's "click"). Starts `debug.step`.
    DebugStepSent = 44,
    /// The frame that shows the step's stop was drawn. Ends `debug.step`.
    DebugStepShown = 45,
}

impl Phase {
    /// Every phase, in discriminant order.
    pub const ALL: [Phase; 46] = [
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
        Phase::ToolchainResolveStart,
        Phase::ToolchainResolveEnd,
        Phase::ExpertSpawned,
        Phase::ExpertInitialized,
        Phase::FormatterPrepareStart,
        Phase::FormatterPrepareEnd,
        Phase::AppInit,
        Phase::WindowOpened,
        Phase::SessionRead,
        Phase::ProjectWalked,
        Phase::FloorHighlighted,
        Phase::JobSpawned,
        Phase::JobExited,
        Phase::CompileRedundant,
        Phase::RuntimeAttached,
        Phase::RuntimeRefreshFullStart,
        Phase::RuntimeRefreshFullEnd,
        Phase::RuntimeRefreshIncrementalStart,
        Phase::RuntimeRefreshIncrementalEnd,
        Phase::RuntimeRefreshFullDrawn,
        Phase::RuntimeRefreshIncrementalDrawn,
        Phase::WorkspaceIndexReady,
        Phase::RunFirstRunStart,
        Phase::RunFirstRunDone,
        Phase::RuntimeRefreshFullWorkers,
        Phase::RuntimeRefreshIncrementalWorkers,
        Phase::AppBrowserReady,
        Phase::AppReloadRequested,
        Phase::AppCompiled,
        Phase::AppResponseOk,
        Phase::RunVmStarted,
        Phase::DebugHit,
        Phase::DebugBreakShown,
        Phase::DebugStepSent,
        Phase::DebugStepShown,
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
            Phase::ToolchainResolveStart => "toolchain.resolve.start",
            Phase::ToolchainResolveEnd => "toolchain.resolve.end",
            Phase::ExpertSpawned => "lsp.expert_spawned",
            Phase::ExpertInitialized => "lsp.expert_initialized",
            Phase::FormatterPrepareStart => "exunit.formatter.start",
            Phase::FormatterPrepareEnd => "exunit.formatter.end",
            Phase::AppInit => "ui.app_init",
            Phase::WindowOpened => "ui.window_opened",
            Phase::SessionRead => "workspace.session_read",
            Phase::ProjectWalked => "workspace.walked",
            Phase::FloorHighlighted => "floor.highlighted",
            Phase::JobSpawned => "job.spawned",
            Phase::JobExited => "job.exited",
            Phase::CompileRedundant => "job.compile_redundant",
            Phase::RuntimeAttached => "runtime.attached",
            Phase::RuntimeRefreshFullStart => "runtime.refresh.full.start",
            Phase::RuntimeRefreshFullEnd => "runtime.refresh.full.end",
            Phase::RuntimeRefreshIncrementalStart => "runtime.refresh.incremental.start",
            Phase::RuntimeRefreshIncrementalEnd => "runtime.refresh.incremental.end",
            Phase::RuntimeRefreshFullDrawn => "runtime.refresh.full.drawn",
            Phase::RuntimeRefreshIncrementalDrawn => "runtime.refresh.incremental.drawn",
            Phase::WorkspaceIndexReady => "index.workspace_ready",
            Phase::RunFirstRunStart => "run.first_run_start",
            Phase::RunFirstRunDone => "run.first_run_done",
            Phase::RuntimeRefreshFullWorkers => "runtime.refresh.full.workers",
            Phase::RuntimeRefreshIncrementalWorkers => "runtime.refresh.incremental.workers",
            Phase::AppBrowserReady => "app.browser_ready",
            Phase::AppReloadRequested => "app.reload_requested",
            Phase::AppCompiled => "app.compiled",
            Phase::AppResponseOk => "app.response_ok",
            Phase::RunVmStarted => "run.vm_started",
            Phase::DebugHit => "debug.hit",
            Phase::DebugBreakShown => "debug.break_shown",
            Phase::DebugStepSent => "debug.step_sent",
            Phase::DebugStepShown => "debug.step_shown",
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
            _ => None,
        }
    }

    /// For a phase that starts a toolchain span (time spent in Mix, the compiler or Expert
    /// rather than in the IDE; tickets.md §3.2), the phase that ends it and the span's name.
    /// Trace files show these spans as complete (`"ph":"X"`) events in the `toolchain`
    /// category; `cargo xtask perf-e2e` subtracts them from a stage to get its IDE overhead.
    pub const fn toolchain_span(self) -> Option<(Phase, &'static str)> {
        match self {
            Phase::ToolchainResolveStart => Some((Phase::ToolchainResolveEnd, "toolchain.resolve")),
            Phase::ExpertSpawned => Some((Phase::ExpertReady, "toolchain.expert")),
            Phase::FormatterPrepareStart => {
                Some((Phase::FormatterPrepareEnd, "toolchain.exunit_formatter"))
            }
            _ => None,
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

/// A set of phases (a bit per discriminant), e.g. the phases a perf run waits for.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct PhaseSet(u64);

impl PhaseSet {
    /// No phases.
    pub const EMPTY: PhaseSet = PhaseSet(0);

    /// The set holding `phases`.
    pub const fn of(phases: &[Phase]) -> PhaseSet {
        let mut bits = 0u64;
        let mut i = 0;
        while i < phases.len() {
            bits |= 1 << phases[i].id();
            i += 1;
        }
        PhaseSet(bits)
    }

    /// This set plus `phase`.
    pub const fn with(self, phase: Phase) -> PhaseSet {
        PhaseSet(self.0 | 1 << phase.id())
    }

    /// Whether `phase` is in the set.
    pub const fn contains(self, phase: Phase) -> bool {
        self.0 & (1 << phase.id()) != 0
    }

    /// Whether every phase of `other` is in this set.
    pub const fn contains_all(self, other: PhaseSet) -> bool {
        self.0 & other.0 == other.0
    }

    /// Whether the set is empty.
    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }

    /// The phases in the set, in discriminant order.
    pub fn iter(self) -> impl Iterator<Item = Phase> {
        Phase::ALL.into_iter().filter(move |p| self.contains(*p))
    }

    /// Parses a comma-separated list of phase names (`"ttw.a,ttw.b"`); `Err` names the first
    /// unknown one. Blank entries are ignored.
    pub fn parse(list: &str) -> Result<PhaseSet, String> {
        let mut set = PhaseSet::EMPTY;
        for name in list.split(',').map(str::trim).filter(|n| !n.is_empty()) {
            match Phase::from_name(name) {
                Some(p) => set = set.with(p),
                None => return Err(name.to_owned()),
            }
        }
        Ok(set)
    }
}

impl From<Phase> for PhaseSet {
    fn from(p: Phase) -> PhaseSet {
        PhaseSet::EMPTY.with(p)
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
    fn phase_sets() {
        assert!(Phase::ALL.len() <= 64, "PhaseSet is a u64");
        let s = super::PhaseSet::parse("editor.file_visible, lsp.expert_ready,").unwrap();
        assert!(s.contains(Phase::FileVisible) && s.contains(Phase::ExpertReady));
        assert!(!s.contains(Phase::FirstFrame));
        assert_eq!(s.iter().count(), 2);
        assert_eq!(super::PhaseSet::parse("nope").unwrap_err(), "nope");
        assert!(super::PhaseSet::parse("").unwrap().is_empty());
        let all = super::PhaseSet::of(&Phase::ALL);
        assert!(all.contains_all(s) && !s.contains_all(all));
    }

    #[test]
    fn toolchain_spans_end_after_they_start() {
        for p in Phase::ALL {
            if let Some((end, name)) = p.toolchain_span() {
                assert_ne!(end, p);
                assert!(name.starts_with("toolchain."));
            }
        }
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
