//! What the attached engine can do (ADR 0550): the `features` list of its `info` answer,
//! as a set the UI reads to enable, grey out or hide each part of the debugger.
//!
//! The engine names its features (atoms, `docs/debug-protocol.md` "Features"); names this
//! crate does not know are ignored (additive schema, ADR 0104). An engine of schema 1 that
//! sends no list is the DBG-02 engine, whose features are [`Features::SCHEMA_1`]. Nothing
//! here is a build-time flag: a later engine that answers with `step` lights up stepping
//! without a UI change.

/// A set of engine features (a bit set; `Copy`).
#[derive(Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct Features(u32);

/// One engine feature, by its wire name.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum Feature {
    /// Line breakpoints: set, clear, list (DBG-02).
    LineBreakpoints,
    /// Breakpoints scoped to a pid or registered name (DBG-02).
    ProcessScope,
    /// Resume one paused process (DBG-02).
    Continue,
    /// Frames and the variables of any frame of a paused process (DBG-02).
    Frames,
    /// Detach: everyone resumes, modules are restored (DBG-02).
    Detach,
    /// The IDE's "compiled" notice (DBG-02).
    ModulesChanged,
    /// Step over, into and out (DBG-04).
    Step,
    /// Run to the cursor's line (DBG-04).
    RunToCursor,
    /// Pause a running process on request.
    Pause,
    /// Evaluate an expression in a paused frame (DBG-05).
    Evaluate,
    /// Watches, re-evaluated at each stop (DBG-05).
    Watches,
    /// Conditional breakpoints (DBG-05).
    Conditions,
    /// Log points (DBG-05).
    LogPoints,
    /// Hit-count breakpoints (DBG-05).
    HitCounts,
    /// Values opened lazily by path and page (DBG-05, E-03 `TermView`).
    ValuePages,
    /// The values of a pipeline's stages (DBG-06).
    PipelineStages,
    /// The paused process's mailbox, links and monitors (DBG-07).
    Mailbox,
    /// Callers waiting on the paused process (DBG-07).
    Callers,
    /// Pause where an exception is raised (DBG-07).
    BreakOnRaise,
    /// Crash events of project processes (DBG-07).
    CrashEvents,
    /// The bounded call history (DBG-07).
    CallHistory,
    /// Breakpoints scoped to a GenServer handling a matching message (DBG-07).
    MessageScope,
    /// Pause (hold) a paused process's callers too (DBG-07).
    HoldCallers,
}

impl Feature {
    /// Every feature, in bit order.
    pub const ALL: [Feature; 23] = [
        Feature::LineBreakpoints,
        Feature::ProcessScope,
        Feature::Continue,
        Feature::Frames,
        Feature::Detach,
        Feature::ModulesChanged,
        Feature::Step,
        Feature::RunToCursor,
        Feature::Pause,
        Feature::Evaluate,
        Feature::Watches,
        Feature::Conditions,
        Feature::LogPoints,
        Feature::HitCounts,
        Feature::ValuePages,
        Feature::PipelineStages,
        Feature::Mailbox,
        Feature::Callers,
        Feature::BreakOnRaise,
        Feature::CrashEvents,
        Feature::CallHistory,
        Feature::MessageScope,
        Feature::HoldCallers,
    ];

    /// The engine's name for it (an atom on the wire).
    pub fn name(self) -> &'static str {
        match self {
            Feature::LineBreakpoints => "line_breakpoints",
            Feature::ProcessScope => "process_scope",
            Feature::Continue => "continue",
            Feature::Frames => "frames",
            Feature::Detach => "detach",
            Feature::ModulesChanged => "modules_changed",
            Feature::Step => "step",
            Feature::RunToCursor => "run_to_cursor",
            Feature::Pause => "pause",
            Feature::Evaluate => "evaluate",
            Feature::Watches => "watches",
            Feature::Conditions => "conditions",
            Feature::LogPoints => "log_points",
            Feature::HitCounts => "hit_counts",
            Feature::ValuePages => "value_pages",
            Feature::PipelineStages => "pipeline_stages",
            Feature::Mailbox => "mailbox",
            Feature::Callers => "callers",
            Feature::BreakOnRaise => "break_on_raise",
            Feature::CrashEvents => "crash_events",
            Feature::CallHistory => "call_history",
            Feature::MessageScope => "message_scope",
            Feature::HoldCallers => "hold_callers",
        }
    }

    /// The feature named `name`, if this crate knows it.
    pub fn from_name(name: &str) -> Option<Feature> {
        Feature::ALL.into_iter().find(|f| f.name() == name)
    }

    fn bit(self) -> u32 {
        1 << self as u8
    }
}

impl Features {
    /// No feature (not attached).
    pub const NONE: Features = Features(0);

    /// The DBG-02 engine (schema 1 without a `features` list).
    pub const SCHEMA_1: Features = Features(
        (1 << Feature::LineBreakpoints as u8)
            | (1 << Feature::ProcessScope as u8)
            | (1 << Feature::Continue as u8)
            | (1 << Feature::Frames as u8)
            | (1 << Feature::Detach as u8)
            | (1 << Feature::ModulesChanged as u8),
    );

    /// The set of `names` (unknown names ignored).
    pub fn from_names<'a>(names: impl IntoIterator<Item = &'a str>) -> Features {
        let mut s = Features::NONE;
        for n in names {
            if let Some(f) = Feature::from_name(n) {
                s.insert(f);
            }
        }
        s
    }

    /// Whether `f` is in the set.
    pub fn has(self, f: Feature) -> bool {
        self.0 & f.bit() != 0
    }

    /// Adds `f`.
    pub fn insert(&mut self, f: Feature) {
        self.0 |= f.bit();
    }

    /// Removes `f` (an engine answered UNKNOWN_METHOD for it).
    pub fn remove(&mut self, f: Feature) {
        self.0 &= !f.bit();
    }

    /// With `f` added.
    pub fn with(mut self, f: Feature) -> Features {
        self.insert(f);
        self
    }

    /// Whether the set is empty.
    pub fn is_empty(self) -> bool {
        self.0 == 0
    }
}

impl std::fmt::Debug for Features {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_set()
            .entries(
                Feature::ALL
                    .iter()
                    .filter(|x| self.has(**x))
                    .map(|x| x.name()),
            )
            .finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_round_trip_and_unknown_names_are_ignored() {
        for f in Feature::ALL {
            assert_eq!(Feature::from_name(f.name()), Some(f));
        }
        let s = Features::from_names(["step", "frames", "teleport"]);
        assert!(s.has(Feature::Step) && s.has(Feature::Frames));
        assert!(!s.has(Feature::Evaluate));
        let mut debug = String::new();
        std::fmt::Write::write_fmt(&mut debug, format_args!("{s:?}")).unwrap();
        assert_eq!(debug, r#"{"frames", "step"}"#);
    }

    #[test]
    fn schema_1_is_the_dbg02_engine() {
        let s = Features::SCHEMA_1;
        for f in [
            Feature::LineBreakpoints,
            Feature::ProcessScope,
            Feature::Continue,
            Feature::Frames,
            Feature::Detach,
            Feature::ModulesChanged,
        ] {
            assert!(s.has(f), "{f:?}");
        }
        assert!(!s.has(Feature::Step) && !s.has(Feature::Mailbox));
        assert_eq!(
            Features::from_names([
                "line_breakpoints",
                "process_scope",
                "continue",
                "frames",
                "detach",
                "modules_changed"
            ]),
            s
        );
    }
}
